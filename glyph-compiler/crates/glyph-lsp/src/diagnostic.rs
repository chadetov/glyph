//! The structured diagnostic every agent-facing surface answers with.
//!
//! One type, serialized by `glyph check --json` / `glyph build --json` and by
//! the `glyph_diagnostics` MCP tool. It used to be two: the CLI's eleven-field
//! struct here and a four-field object assembled inside the MCP server, with
//! `help` concatenated onto `message` and `severity`, `stage`, `file`, `union`
//! and `missing_variants` dropped. An agent reading both got two shapes for one
//! fact, which makes both untrustworthy (G219). The type lives in this crate
//! because `glyph-cli` depends on `glyph-lsp` and not the other way round, so
//! this is the lowest place both surfaces reach.
//!
//! The shape round-trips (it deserializes as well as serializes) because
//! `glyph run` caches a build's diagnostics beside its output in this format.
//!
//! A resolve/typecheck/emit diagnostic that lands inside a top-level
//! declaration also carries `entity`, the same `module::name` identity
//! `glyph_variants` reports for a match site over that declaration (0.1.107).
//! An agent can then act on a batch of diagnostics by entity without
//! re-deriving "which function is this" from a line number, which shifts
//! under every unrelated edit above the site. A diagnostic from a stage that
//! has no parsed module to look the entity up in (a parse failure, or a `tsc`
//! error that could not be remapped onto Glyph at all) carries no entity
//! rather than a guess.

use serde::{Deserialize, Serialize};

use glyph_ast::Span;
use glyph_db::{Db, SourceFile};
use glyph_emit::{EmitError, ProjectTables};
use glyph_parser::ParseError;
use glyph_resolver::{ImportPolicy, ResolveError};
use glyph_typechecker::{AlternativesKind, DiagnosticDecl, Severity, TypeError};

/// One structured diagnostic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    /// `"error"` or `"warning"`.
    pub severity: String,
    pub message: String,
    /// The file the diagnostic is in, as a path: the module's path under the
    /// root its identities are counted from, plus `.glyph`
    /// (`queries/report.glyph`).
    ///
    /// It used to be the module name (`"main"`), which is not a path and which
    /// an agent could not open (G220). A `tsc` error that was never mapped back
    /// onto Glyph source carries the `.ts` path it came with, because that is
    /// the file it is about.
    pub file: String,
    /// The module half of every identity in this diagnostic, which is what
    /// `entity` and `cause` are qualified with. Always present, as an explicit
    /// `null` for a diagnostic about no Glyph module (an unmapped `tsc`
    /// error). Carried beside `file` because a consumer joining a diagnostic
    /// to `glyph_symbol` or `glyph_variants` needs the module key those tools
    /// take, not a path.
    #[serde(default)]
    pub module: Option<String>,
    pub range: Range,
    /// The compiler stage (`parse`/`format`/`collect`/`resolve`/`import`/
    /// `lint`/`typecheck`/`emit`/`tsc`).
    pub stage: String,
    /// The `module::name` identity of the top-level declaration this
    /// diagnostic belongs to, when one is known: the name the checker carried
    /// on the error (`TypeError::decl_name`) when it had the declaration in
    /// hand, otherwise the declaration whose span contains the diagnostic
    /// (see `entity_id`).
    ///
    /// Always present, as an explicit `null` when there is none, so a consumer
    /// reads this field the same way here and from the `glyph_diagnostics` MCP
    /// tool instead of testing for a missing key on one surface and a null on
    /// the other (G184). `default` keeps a cache written before the field
    /// existed readable.
    #[serde(default)]
    pub entity: Option<String>,
    /// The union this diagnostic is about, when it is about one: the
    /// exhaustiveness errors, which name a union and a set of its variants in
    /// their message. An agent repairing a non-exhaustive match needs the
    /// union's name to ask which other sites match on it, and reading that
    /// back out of the sentence is a regex over prose the compiler is free to
    /// rewrite (G195).
    ///
    /// Always present, as an explicit `null` when the diagnostic is about no
    /// union, for the same reason `entity` is (G184): one spelling of absence.
    #[serde(default)]
    pub union: Option<UnionEntity>,
    /// The variants the match leaves unmentioned, in declaration order and
    /// unquoted. Explicit `null` on a diagnostic that reports no such set,
    /// never an empty list, which would say "none are missing".
    #[serde(default)]
    pub missing_variants: Option<Vec<String>>,
    /// The required fields a refused record lacks, in the declared record's
    /// order, on an E0204 or E0211 whose value is a record missing one: an
    /// object literal against a declared record, or a JSX component element
    /// against its props record. `tsc` names the property in its sentence
    /// and Glyph used to say only "found `record`"; the checker read the
    /// declared field set to decide the refusal, so the names were in hand.
    ///
    /// Explicit `null` on every other diagnostic, never an empty list, for the
    /// reason `missing_variants` is.
    #[serde(default)]
    pub missing_fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The type this position required, as the checker displays it, on the
    /// diagnostics that compare two types (E0203, E0204, E0211). The message
    /// says the same thing in a sentence; this is the same fact as a field, so
    /// reading it is not a regex over prose the compiler is free to rewrite
    /// (G220).
    ///
    /// Always present, as an explicit `null` on a diagnostic that compares no
    /// types, for the reason `entity` is (G184): one spelling of absence. A
    /// wrong argument *count* is not a type comparison and answers `null`
    /// here; its two numbers stay in its sentence rather than arriving under a
    /// key a consumer reads as a type.
    #[serde(default)]
    pub expected: Option<String>,
    /// The type found at this position. Answers for one class more than
    /// `expected`: a diagnostic that names a single offending type and states
    /// its requirement in prose has an `actual` and no `expected`.
    #[serde(default)]
    pub actual: Option<String>,
    /// The symbol at fault, as `module::name`, when it is a declaration other
    /// than the one the diagnostic sits in.
    ///
    /// `entity` is the enclosing declaration: for `o.totl` inside `fn main` it
    /// is `main::main`, which is where to look and not what is wrong. This is
    /// what is wrong: the record for a field typo, the union for a missing
    /// arm. A diagnostic whose symbol at fault *is* its enclosing declaration
    /// answers `null` rather than repeating `entity` under a second key, and
    /// so does one with no declaration to address.
    #[serde(default)]
    pub cause: Option<String>,
    /// What may legally stand where the offending thing stands, when the
    /// compiler holds a finite list of it: the record's own fields against a
    /// field typo, the module's exports against an unknown import, the values
    /// a string-literal union accepts, the one variant a mistyped pattern head
    /// most likely meant.
    ///
    /// `null` is the compiler having no enumerable set, never "anything goes".
    #[serde(default)]
    pub alternatives: Option<Vec<String>>,
    /// What kind of thing `alternatives` holds: `"variants"` for a tagged
    /// union's variant names, `"literals"` for a string-literal union's
    /// contents with the quotes stripped, `"fields"` for a record's own
    /// fields, `"members"` for the members TypeScript's library gives an
    /// array, a string or a number (no declaration holds them), `"exports"`
    /// for a module's export list.
    ///
    /// The kinds arrived under one key and the wire could not tell them
    /// apart: `["Pending", "Paid"]` and `["read", "write"]` are both lists of
    /// bare names, and a consumer writing one of them has to put quotes round
    /// the second and not round the first. Reading the declared type back
    /// through `glyph_symbol` answered for a declared union and answered
    /// nothing for one written inline. The compiler knows which at the moment
    /// it builds the list, so the kind is set there and never guessed here.
    ///
    /// Non-null exactly when `alternatives` is, so the pair reads as one fact.
    #[serde(default)]
    pub alternatives_kind: Option<String>,
    /// The other names a reader of this diagnostic has to know about: the
    /// union's whole variant list on a non-exhaustive match, in declaration
    /// order. `missing_variants` is the gap; this is the set it came out of,
    /// so the arms an agent writes sit in the `match` the union actually has.
    #[serde(default)]
    pub related: Option<Vec<String>>,
    /// Where the code's own explanation is. The same pointer the terminal
    /// renderer prints under the diagnostic, as two addressable strings rather
    /// than one sentence, built by the one function both surfaces call.
    /// `null` for a `tsc` passthrough code, which has no Glyph documentation.
    #[serde(default)]
    pub explain: Option<ExplainPointer>,
    /// The query that lists the other sites this diagnostic's repair has to
    /// look at, when there are some: every `match` over the union an E0200
    /// misses variants of, every site that depends on the declared type an
    /// E0211 or E0204 was refused against, the fields of the record an E0210
    /// names, the exports of the module an E0105 imports from.
    ///
    /// The terminal prints the same query as a `next:` line in the note, the
    /// language server appends it to the message, and this carries it as a
    /// command to run and as the MCP tool and arguments that answer it, so
    /// the three surfaces name one question. Always present, as an explicit
    /// `null` when the diagnostic has no such query or the surface could not
    /// spell the file paths it needs (G184).
    #[serde(default)]
    pub next: Option<NextQuery>,
    /// What `next` is about, read off the error when it is built. The file
    /// paths a query takes are the surface's to spell (the command line's
    /// are relative to where it ran, the MCP server's to its root), so the
    /// subject is kept here and `attach_next` turns it into `next`.
    ///
    /// Never serialized: `next` is the fact on the wire.
    #[serde(skip)]
    pub next_subject: Option<NextSubject>,
    /// The message with its suggestion left out, when the message carries
    /// one; `None` when the message is its own subject (see `subject`).
    ///
    /// Never serialized: `glyph check --json` and the MCP tool report the
    /// message, and this exists for one reader, the `glyph/applyEdit` gate,
    /// which computes it fresh on both sides of an edit.
    #[serde(skip)]
    pub subject: Option<String>,
    /// Text the checker has decided belongs at the start of the range, when
    /// that insertion is the whole repair: `mut ` before an E0240 call that
    /// stands as a statement whose value nothing reads (G380). `glyph fix`
    /// applies it as given rather than working the shape out a second time,
    /// so the checker and the fix cannot disagree about which calls take it
    /// (record 151, F1).
    ///
    /// Never serialized, like `subject`: it is read in-process by the fix.
    #[serde(skip)]
    pub insert_before: Option<String>,
    /// The byte `insert_before` replaces from, up to the start of the range,
    /// when the insertion takes the place of text rather than going before
    /// it: the `let _ = ` of an E0240 call whose value was thrown away
    /// becomes `mut ` (record 157, section 2b). `None` inserts at the range.
    ///
    /// Never serialized, like `insert_before`.
    #[serde(skip)]
    pub insert_replaces_from: Option<u32>,
    /// The rewrite the checker decided repairs this diagnostic, or why none
    /// is determined: an E0242 call moved into its `std/*` form, with the
    /// module to import (G392, D56). `glyph fix` applies it as given, like
    /// `insert_before`, so the checker and the fix decide it once.
    ///
    /// Never serialized: it is read in-process by the fix.
    #[serde(skip)]
    pub repair: Option<glyph_typechecker::AbsentRepair>,
    /// The keys an object literal writes, on an E0210 about one of them
    /// (D57). `glyph fix` reads it so a rename to a field the literal already
    /// writes is declined rather than writing that field twice.
    ///
    /// Never serialized: it is read in-process by the fix.
    #[serde(skip)]
    pub literal_keys: Option<Vec<String>>,
}

/// Where to read a diagnostic code's explanation.
///
/// The terminal renderer has appended `docs: <url> (or run `glyph --explain
/// E0200`)` under every Glyph diagnostic for a long time, and the JSON stopped
/// before it, so the one surface written for machines was the one that did not
/// say where the explanation is (G220). Two fields rather than the sentence,
/// because a consumer wants to open one or run the other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplainPointer {
    /// The command that prints it, and `--json` after it prints it as data.
    pub command: String,
    /// The catalogue section for the same code.
    pub docs: String,
}

/// The explanation pointer for `code`, or `None` for a code Glyph does not
/// document (a `tsc` passthrough, `TS2339`).
///
/// One builder, read by the ariadne renderer's note and by the `explain` field
/// of every structured diagnostic, so the terminal and the JSON cannot point at
/// two different places.
pub fn explain_pointer(code: &str) -> Option<ExplainPointer> {
    code.starts_with('E').then(|| ExplainPointer {
        command: format!("glyph --explain {code}"),
        docs: format!(
            "https://github.com/chadetov/glyph/blob/main/docs/error-codes.md#{}",
            code.to_lowercase()
        ),
    })
}

/// The query that lists the other sites a diagnostic's repair has to look at
/// (see `Diagnostic::next`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NextQuery {
    /// The command line that asks it, with real names and paths, runnable as
    /// written from the directory the check ran in.
    pub command: String,
    /// The MCP tool that answers the same question.
    pub tool: String,
    /// That tool's arguments, as an MCP client sends them.
    pub arguments: serde_json::Value,
    /// What the answer lists, as a phrase: "every `match` over `Shape`".
    pub lists: String,
}

impl NextQuery {
    /// The line the terminal prints in the note and the language server
    /// appends to the message.
    pub fn line(&self) -> String {
        format!("next: `{}` lists {}", self.command, self.lists)
    }
}

/// What a diagnostic's next query is about, before the surface spells the
/// paths it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextSubject {
    /// Every `match` over a tagged union. `module` is the module declaring
    /// it; `None` for a prelude or stdlib union, which is asked of the
    /// diagnostic's own file by the name that file writes.
    MatchSites { module: Option<String>, name: String },
    /// Every site that depends on a function's declared signature: the
    /// callee whose parameter refused an argument, the function whose
    /// declared return refused a returned value.
    DeclaredType { module: String, name: String },
    /// Every read of a module `const` whose declared type refused a value,
    /// asked of the file that declares it.
    ConstReaders { module: String, name: String },
    /// The fields and variants of a declared type.
    Shape { module: String, name: String },
    /// What one module exports.
    Exports { module: String },
    /// Every declaration whose name contains this one.
    Declared { name: String },
    /// Every module of the project.
    Modules,
}

impl NextSubject {
    /// The query, given the diagnostic's own file as the surface spells it
    /// and its module. `None` when a path the query needs cannot be spelled
    /// from that file: a query with a guessed path is not runnable as
    /// written, and `next` promises that it is.
    pub fn query(&self, this_file: &str, this_module: &str) -> Option<NextQuery> {
        // A module's file is the project root plus its module path, and the
        // diagnostic's own file is the same root plus this module's path, so
        // the root is what is left of `this_file` once its module path is cut.
        let file_of = |module: &str| -> Option<String> {
            let root = this_file.strip_suffix(&format!("{this_module}.glyph"))?;
            Some(format!("{root}{module}.glyph"))
        };
        let this = this_file.to_string();
        Some(match self {
            NextSubject::MatchSites { module, name } => {
                let path = match module {
                    Some(m) => file_of(m)?,
                    None => this,
                };
                NextQuery::build(
                    "variants",
                    "glyph_variants",
                    &[("path", path), ("name", name.clone())],
                    format!("every `match` over `{name}` and the variants each one names"),
                )
            }
            NextSubject::DeclaredType { module, name } => {
                let mut q = NextQuery::build(
                    "impact",
                    "glyph_impact",
                    &[
                        ("entity", format!("{module}::{name}")),
                        ("change", "change_signature_type".to_string()),
                        ("path", this),
                    ],
                    format!(
                        "every site that depends on the declared type of `{module}::{name}` and which of them break if it changes"
                    ),
                );
                q.arguments["change"] = serde_json::json!({ "kind": "change_signature_type" });
                q
            }
            NextSubject::ConstReaders { module, name } => NextQuery::build(
                "references",
                "glyph_references",
                &[("path", file_of(module)?), ("name", name.clone())],
                format!("every read of `{module}::{name}`, each of which depends on its declared type"),
            ),
            NextSubject::Shape { module, name } => NextQuery::build(
                "symbol",
                "glyph_symbol",
                &[("entity", format!("{module}::{name}")), ("path", this)],
                format!("the fields and variants of `{module}::{name}`"),
            ),
            NextSubject::Exports { module } => NextQuery::build(
                "exports",
                "glyph_exports",
                &[("module", module.clone()), ("path", this)],
                format!("what `{module}` exports, with signatures"),
            ),
            NextSubject::Declared { name } => NextQuery::build(
                "symbols",
                "glyph_symbols",
                &[("query", name.clone())],
                format!("every declaration in the project whose name contains `{name}`"),
            ),
            NextSubject::Modules => NextQuery::build(
                "map",
                "glyph_map",
                &[("path", this)],
                "every module of the project with its exports and imports".to_string(),
            ),
        })
    }
}

impl NextQuery {
    /// One query from its flags, so the command and the tool's arguments are
    /// written from one list and cannot name two questions. A flag's
    /// argument key is its name with `-` for `_`, which is the rule every
    /// `glyph query` verb follows.
    fn build(verb: &str, tool: &str, flags: &[(&str, String)], lists: String) -> NextQuery {
        let mut command = format!("glyph query {verb}");
        let mut arguments = serde_json::Map::new();
        for (key, value) in flags {
            command.push_str(&format!(" --{} {}", key.replace('_', "-"), shell_word(value)));
            arguments.insert((*key).to_string(), serde_json::Value::String(value.clone()));
        }
        NextQuery {
            command,
            tool: tool.to_string(),
            arguments: serde_json::Value::Object(arguments),
            lists,
        }
    }
}

/// `value` as one shell word: bare when it holds nothing a POSIX shell would
/// split or expand, single-quoted otherwise.
pub(crate) fn shell_word(value: &str) -> String {
    let bare = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:@".contains(c));
    if bare {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// The union a diagnostic concerns, addressed rather than described.
///
/// `name` is what `glyph_variants` takes; `declaration` is the `module::name`
/// identity that tool reports back for the same declaration, so an answer and
/// a diagnostic can be cross-referenced. The shape is the one the MCP tools
/// already report a match-coverage type end under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnionEntity {
    /// `"declaration"` for a union declared in a project module,
    /// `"builtin"` for a prelude or stdlib one.
    pub kind: String,
    /// The module the union is declared in, counted from the same root the
    /// diagnostic's `entity` is counted from, so one declaration has one
    /// spelling within a diagnostic. `null` for a builtin.
    pub module: Option<String>,
    pub name: String,
    /// `module::name`. `null` for a builtin: a key invented for `Result`
    /// would name a module no project has.
    pub declaration: Option<String>,
}

impl UnionEntity {
    /// Qualify a union the checker named, given `this_module`: the module half
    /// of the file the diagnostic is on. A union declared in that file carries
    /// no module of its own on the error, precisely so this is the string that
    /// fills it in.
    pub fn new(union: &DiagnosticDecl, this_module: &str) -> Self {
        UnionEntity {
            kind: union.kind().to_string(),
            module: union.module(this_module).map(str::to_string),
            name: union.name().to_string(),
            declaration: union.declaration(this_module),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Range {
    pub start: Pos,
    pub end: Pos,
}

/// A source position: 1-based `line`/`col` plus the byte `offset`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
    pub offset: u32,
}

impl Diagnostic {
    /// Build a diagnostic, computing line/col for the span's endpoints from
    /// `source`.
    ///
    /// `module` is the file's module half, counted from the root the calling
    /// surface counts every identity from (D41/G180). `file` is derived from
    /// it rather than passed, so the path and the module key cannot name two
    /// different files, and so both surfaces spell the path the same way: the
    /// two agree on the module half already, and a second argument would be a
    /// second place for them to disagree.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        module: &str,
        source: &str,
        span: Span,
        code: &str,
        severity: &str,
        stage: &str,
        message: String,
        help: Option<&str>,
        note: Option<&str>,
        entity: Option<String>,
    ) -> Self {
        Diagnostic {
            code: code.to_string(),
            severity: severity.to_string(),
            message,
            file: format!("{module}.glyph"),
            module: Some(module.to_string()),
            range: Range {
                start: pos_of(source, span.start),
                end: pos_of(source, span.end),
            },
            stage: stage.to_string(),
            entity,
            union: None,
            missing_variants: None,
            missing_fields: None,
            help: help.map(str::to_string),
            note: note.map(str::to_string),
            expected: None,
            actual: None,
            cause: None,
            alternatives: None,
            alternatives_kind: None,
            related: None,
            explain: explain_pointer(code),
            next: None,
            next_subject: None,
            subject: None,
            insert_before: None,
            insert_replaces_from: None,
            repair: None,
            literal_keys: None,
        }
    }

    /// Spell this diagnostic's next query against `this_file`, the path the
    /// calling surface reports the diagnostic's own file under: relative to
    /// where `glyph check` ran, to the MCP server's root, or absolute in the
    /// editor. Leaves `next` null when there is no subject or no module.
    pub fn attach_next(&mut self, this_file: &str) {
        let Some(module) = self.module.as_deref() else { return };
        // Module paths are written with `/`, so a path the platform spells
        // with `\` is put in the same form before one is cut from the other.
        let this_file = match cfg!(windows) {
            true => this_file.replace('\\', "/"),
            false => this_file.to_string(),
        };
        self.next = self
            .next_subject
            .as_ref()
            .and_then(|s| s.query(&this_file, module));
    }

    /// `attach_next`, by value.
    pub fn with_next_at(mut self, this_file: &str) -> Self {
        self.attach_next(this_file);
        self
    }

    /// Attach the subject `next` will be spelled from.
    fn with_next_subject(mut self, subject: Option<NextSubject>) -> Self {
        self.next_subject = subject;
        self
    }

    /// What this diagnostic says is wrong, without what it suggests doing
    /// about it: the message rendered with its suggestion fields cleared
    /// (review 88, 4b).
    ///
    /// A suggestion is computed from another declaration, often in another
    /// file: E0105 lists the exports of the module it imports from, E0210
    /// names the record's nearest field. An edit to that other file rewrites
    /// the suggestion and leaves the defect where it was, so the gate, which
    /// asks whether a diagnostic is the same one it saw before the edit,
    /// compares subjects. What the defect itself lists (the variants an
    /// E0200 misses) is not a suggestion and stays in the subject.
    pub fn subject(&self) -> &str {
        self.subject.as_deref().unwrap_or(&self.message)
    }

    /// Attach the insertion the checker decided is the whole repair, and the
    /// byte it replaces from when it takes the place of text.
    fn with_insertion(mut self, insertion: Option<(&str, Option<u32>)>) -> Self {
        self.insert_before = insertion.map(|(text, _)| text.to_string());
        self.insert_replaces_from = insertion.and_then(|(_, from)| from);
        self
    }

    /// Attach the rewrite the checker decided repairs this diagnostic.
    fn with_repair(mut self, repair: Option<glyph_typechecker::AbsentRepair>) -> Self {
        self.repair = repair;
        self
    }

    /// Attach the keys of the object literal an E0210 is about.
    fn with_literal_keys(mut self, keys: Option<Vec<String>>) -> Self {
        self.literal_keys = keys;
        self
    }

    /// Attach the subject, when the message carries a suggestion.
    fn with_subject(mut self, subject: Option<String>) -> Self {
        self.subject = subject;
        self
    }

    /// Attach the union this diagnostic concerns and the variants it reports
    /// unmentioned. Separate from `new` because most diagnostics are about no
    /// union at all, and because an argument list this long is already the
    /// wrong shape to add two more to.
    fn about_union(
        mut self,
        union: Option<UnionEntity>,
        missing_variants: Option<Vec<String>>,
    ) -> Self {
        self.union = union;
        self.missing_variants = missing_variants;
        self
    }

    /// Attach the required fields a refused record lacks. Separate from
    /// `with_facts` for the reason `about_union` is: one more argument on an
    /// already long list, for a fact only two codes carry.
    fn missing_fields(mut self, missing_fields: Option<Vec<String>>) -> Self {
        self.missing_fields = missing_fields;
        self
    }

    /// Attach the facts the error variant carried by name: the two types it
    /// compared, the symbol at fault, the legal alternatives, the related set.
    ///
    /// Separate from `new` for the same reason `about_union` is, and taken as
    /// one call so a stage that has none of them says so once.
    fn with_facts(
        mut self,
        expected: Option<String>,
        actual: Option<String>,
        cause: Option<String>,
        alternatives: Option<Vec<String>>,
        alternatives_kind: Option<AlternativesKind>,
        related: Option<Vec<String>>,
    ) -> Self {
        self.expected = expected;
        self.actual = actual;
        self.cause = cause;
        self.alternatives = alternatives;
        self.alternatives_kind = alternatives_kind.map(|k| k.as_str().to_string());
        self.related = related;
        self
    }
}

/// 1-based line/column (and the byte offset) of `offset` within `source`.
pub fn pos_of(source: &str, offset: u32) -> Pos {
    let clamped = (offset as usize).min(source.len());
    let mut line = 1u32;
    let mut last_line_start = 0usize;
    for (i, b) in source.as_bytes().iter().enumerate() {
        if i >= clamped {
            break;
        }
        if *b == b'\n' {
            line += 1;
            last_line_start = i + 1;
        }
    }
    // Column counts characters, not bytes, from the line start.
    let col = source[last_line_start..clamped].chars().count() as u32 + 1;
    Pos { line, col, offset }
}

/// A parse error carries no structured facts. It has no types to compare, no
/// resolved declaration to name as the cause, and no enumerable alternative
/// set: the parser refuses a shape, and every fact it holds is already in the
/// message and the help. The five fields are explicit nulls rather than absent
/// keys, which is the same rule `entity` follows (G184).
pub fn from_parse_error(module: &str, source: &str, err: &ParseError) -> Diagnostic {
    // No `entity`: a file that failed to parse has no declaration table to
    // look one up in.
    Diagnostic::new(
        module,
        source,
        err.span(),
        err.code(),
        "error",
        "parse",
        format!("{err}"),
        err.help().as_deref(),
        None,
        None,
    )
}

/// `E0500`: `glyph fmt` refuses the file, because a comment sits where the
/// canonical layout has no place for one (D14, record 97). A warning: where a
/// comment sits does not change what the program means, so it never blocks a
/// later stage, and `glyph check` still exits 0; `glyph fmt --check` is the
/// gate on layout. The span is the comment's, the message says which
/// construct holds it, and the help is the one move that gives it a place.
pub fn from_format_refusal(
    module_path: &str,
    source: &str,
    refusal: &glyph_formatter::Refusal,
    module: &glyph_ast::Module,
) -> Diagnostic {
    Diagnostic::new(
        module_path,
        source,
        refusal.span,
        "E0500",
        "warning",
        "format",
        refusal.problem.clone(),
        Some(&refusal.fix),
        None,
        entity_id(module_path, module, refusal.span.start),
    )
}

/// A test annotation written inside a `///` comment (G885): `@example`, or
/// `@doc` with a `@run` block below it in the same run of `///` lines.
///
/// `///` is reserved for doc comments (D14) and reads as a line comment, so
/// the test never runs and nothing else says so. A reader who writes the
/// annotation in the doc-comment habit of Rust or C# gets a green build that
/// looks like a passing one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentedTest {
    /// The `///` comment carrying `@example` or `@doc`, from its first `/`.
    pub span: Span,
    pub kind: CommentedTestKind,
    /// The comment's text after `///`, trimmed: `@example one() == 1`.
    pub annotation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentedTestKind {
    /// `/// @example ...`.
    Example,
    /// `/// @doc ...` with a `@run` in the same run of `///` lines.
    DocRun,
}

/// Every `///` comment in `source` that holds a test annotation (G885).
///
/// The comments come from the parser, which knows where JSX text and
/// strings are, so a `///` inside a `@doc` string is not read. A file that
/// does not parse gives none; its parse error is reported instead.
pub fn commented_tests(source: &str) -> Vec<CommentedTest> {
    if !source.contains("///") {
        return Vec::new();
    }
    let (parsed, comments) = glyph_parser::parse_with_comments(source);
    if parsed.is_err() {
        return Vec::new();
    }
    // The text after `///`, for a comment that is a `///` one. `////` and
    // longer runs of slashes are ordinary comments, as in Rust.
    let doc_body = |text: &str| -> Option<String> {
        let rest = text.strip_prefix("///")?;
        if rest.starts_with('/') {
            return None;
        }
        Some(rest.trim().to_string())
    };
    let starts_with_word = |body: &str, word: &str| {
        body.strip_prefix(word)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    };
    let line_of = |offset: u32| source[..offset as usize].matches('\n').count();
    let mut out = Vec::new();
    for (i, c) in comments.iter().enumerate() {
        let Some(body) = doc_body(&c.text) else { continue };
        if starts_with_word(&body, "@example") {
            out.push(CommentedTest {
                span: c.span,
                kind: CommentedTestKind::Example,
                annotation: body,
            });
        } else if starts_with_word(&body, "@doc") {
            // The run of `///` lines this one opens: each next comment on
            // the next line.
            let mut line = line_of(c.span.start);
            let mut has_run = body.contains("@run");
            for next in &comments[i + 1..] {
                let Some(next_body) = doc_body(&next.text) else { break };
                let next_line = line_of(next.span.start);
                if next_line != line + 1 {
                    break;
                }
                line = next_line;
                has_run |= next_body.contains("@run");
            }
            if has_run {
                out.push(CommentedTest {
                    span: c.span,
                    kind: CommentedTestKind::DocRun,
                    annotation: body,
                });
            }
        }
    }
    out
}

/// `E0405`: a test annotation inside a `///` comment (G885). A warning,
/// because `///` is reserved for doc comments (D14) and the text inside one
/// is not an error; what is wrong is that the author believes a test runs.
pub fn from_commented_test(
    module_path: &str,
    source: &str,
    test: &CommentedTest,
    module: &glyph_ast::Module,
) -> Diagnostic {
    let (message, help) = commented_test_text(test);
    Diagnostic::new(
        module_path,
        source,
        test.span,
        "E0405",
        "warning",
        "lint",
        message,
        Some(&help),
        None,
        entity_id(module_path, module, test.span.start),
    )
}

/// The message and the help of an `E0405`, shared by the terminal and the
/// structured form so the two say one thing.
pub fn commented_test_text(test: &CommentedTest) -> (String, String) {
    match test.kind {
        CommentedTestKind::Example => (
            "`@example` inside a `///` comment is not run; write it as an `@example` line above the declaration"
                .to_string(),
            format!("drop the `///`, so the line reads `{}`", test.annotation),
        ),
        CommentedTestKind::DocRun => (
            "`@doc` inside a `///` comment is not run; write it as a `@doc` line above the declaration"
                .to_string(),
            "write the text as a `@doc \"\"\"...\"\"\"` string above the declaration, so its `glyph @run` blocks run"
                .to_string(),
        ),
    }
}

pub fn from_resolve_error(
    module_path: &str,
    source: &str,
    err: &ResolveError,
    module: &glyph_ast::Module,
) -> Diagnostic {
    let severity = match err.severity() {
        glyph_resolver::Severity::Warning => "warning",
        glyph_resolver::Severity::Error => "error",
    };
    Diagnostic::new(
        module_path,
        source,
        err.span(),
        err.code(),
        severity,
        stage_label_for(err),
        format!("{err}"),
        err.help().as_deref(),
        None,
        entity_id(module_path, module, err.span().start),
    )
    // The resolver compares no types and, on an unknown import, names a symbol
    // that does not exist, so there is no `cause` to give. What it does hold is
    // the module's export list, which is what it checked the name against.
    .with_facts(
        None,
        None,
        None,
        err.alternatives(),
        err.alternatives_kind(),
        None,
    )
    .with_subject(resolve_subject(err))
    .with_next_subject(resolve_next(err))
}

/// The next query a resolver error names: the exports of the module an
/// import asked a name of, where a name that resolves to nothing is
/// declared, and the modules there are when an import names none of them.
/// Every other resolver error is about its own site.
fn resolve_next(err: &ResolveError) -> Option<NextSubject> {
    match err {
        ResolveError::UnknownExportedName { module, .. } => Some(NextSubject::Exports {
            module: module.clone(),
        }),
        ResolveError::UnresolvedName { name, .. } => Some(NextSubject::Declared { name: name.clone() }),
        ResolveError::UnresolvedModule { .. } => Some(NextSubject::Modules),
        _ => None,
    }
}

/// The next query a checker error names. An exhaustiveness error over a
/// union asks for every `match` over it; a value refused against a
/// declaration's declared type asks what else depends on that type; a field
/// read a record does not declare asks for the record's fields.
fn type_next(err: &TypeError, module_path: &str) -> Option<NextSubject> {
    if let Some(union) = err.union() {
        return Some(match union {
            DiagnosticDecl::Builtin { name, .. } => NextSubject::MatchSites {
                module: None,
                name: name.clone(),
            },
            _ => NextSubject::MatchSites {
                module: union.module(module_path).map(str::to_string),
                name: union.name().to_string(),
            },
        });
    }
    let declared = |d: &DiagnosticDecl| match d {
        DiagnosticDecl::Builtin { .. } => None,
        _ => Some((d.module(module_path)?.to_string(), d.name().to_string())),
    };
    match err {
        TypeError::TypeMismatch { .. } | TypeError::ArgumentTypeMismatch { .. } => {
            let by = err.declared_by()?;
            let (module, name) = declared(&by.decl)?;
            Some(match by.kind {
                glyph_typechecker::DeclaredKind::Callable => NextSubject::DeclaredType { module, name },
                glyph_typechecker::DeclaredKind::Const => NextSubject::ConstReaders { module, name },
            })
        }
        TypeError::UnknownField { .. } => {
            let (module, name) = declared(err.cause()?)?;
            Some(NextSubject::Shape { module, name })
        }
        // D105: the payload the unfinished arm's value is built from, when
        // the variant has a declared one.
        TypeError::UnfinishedTodo { .. } => {
            let (module, name) = declared(err.cause()?)?;
            Some(NextSubject::Shape { module, name })
        }
        // E0305: every `match` over the scrutinee's tagged union, where the
        // same repeated arm may stand too.
        TypeError::ShadowedMatchArm { union: Some(u), .. } => Some(match u {
            DiagnosticDecl::Builtin { name, .. } => NextSubject::MatchSites {
                module: None,
                name: name.clone(),
            },
            _ => NextSubject::MatchSites {
                module: u.module(module_path).map(str::to_string),
                name: u.name().to_string(),
            },
        }),
        // Record 391: what `std/schema` exports, where `schema.schema` is
        // listed as unavailable from Glyph and pointed at `T.schema`.
        TypeError::SchemaNeedsPredicate { .. } => Some(NextSubject::Exports { module: "std/schema".to_string() }),
        // G729: the type an arm that can never match was written against,
        // when the scrutinee's type is a declaration.
        // G911: a variant head or an array pattern over a `Nullable`, whose
        // repair is a function of `std/nullable`.
        TypeError::ImpossibleArm {
            kind: glyph_typechecker::ImpossibleArmKind::NullableVariant | glyph_typechecker::ImpossibleArmKind::NullableArray,
            ..
        } => Some(NextSubject::Exports { module: "std/nullable".to_string() }),
        TypeError::ImpossibleArm { .. } => {
            let (module, name) = declared(err.cause()?)?;
            Some(NextSubject::Shape { module, name })
        }
        _ => None,
    }
}

pub fn from_type_error(
    module_path: &str,
    source: &str,
    err: &TypeError,
    module: &glyph_ast::Module,
) -> Diagnostic {
    let severity = match err.severity() {
        Severity::Warning => "warning",
        Severity::Error => "error",
    };
    Diagnostic::new(
        module_path,
        source,
        err.span(),
        err.code(),
        severity,
        "typecheck",
        format!("{err}"),
        err.help().as_deref(),
        err.note_in(source).as_deref(),
        // A checker that knew the declaration when it raised the error says
        // so on the error itself (`decl_name`), because some diagnostics are
        // reported at a span no declaration contains: an annotation is parsed
        // before the keyword a `Decl` span starts at, so the walk below would
        // report "no declaration here" for one. The walk answers the rest.
        err.decl_name()
            .map(|name| format!("{module_path}::{name}"))
            .or_else(|| entity_id(module_path, module, err.span().start)),
    )
    // The other entity an exhaustiveness error concerns: the union itself,
    // and the variants it leaves unmentioned. Qualified with `module_path`,
    // the same module string `entity` above is qualified with, so one
    // declaration has one spelling inside one diagnostic.
    .about_union(
        err.union().map(|u| UnionEntity::new(u, module_path)),
        err.missing_variants().map(<[String]>::to_vec),
    )
    // The facts the variant carried by name. `cause` is qualified with the
    // same module string as `entity` and the union, for the same reason.
    .with_facts(
        err.expected().map(str::to_string),
        err.actual().map(str::to_string),
        err.cause().and_then(|d| d.declaration(module_path)),
        err.alternatives(),
        err.alternatives_kind(),
        err.related(),
    )
    .missing_fields(err.missing_fields().map(<[String]>::to_vec))
    .with_subject(type_subject(err))
    .with_next_subject(type_next(err, module_path))
    .with_insertion(match err {
        // A sort with no comparator over values that are not text takes a
        // comparator as well as the `mut` (G388), which only the help writes.
        TypeError::MutationOutsideMut { comparator_missing: true, .. } => None,
        TypeError::MutationOutsideMut { kind: glyph_typechecker::MutationSite::Statement, .. } => Some(("mut ", None)),
        TypeError::MutationOutsideMut {
            kind: glyph_typechecker::MutationSite::Discarded { let_start },
            ..
        } => Some(("mut ", Some(*let_start))),
        _ => None,
    })
    .with_repair(match err {
        TypeError::AbsentBuiltinResult { repair, .. }
        | TypeError::CoalesceOnTagged { repair, .. }
        | TypeError::DeadCoalesce { repair, .. } => Some(repair.clone()),
        TypeError::AbsentRead { repair, .. } => repair.clone(),
        _ => None,
    })
    .with_literal_keys(match err {
        TypeError::UnknownField { literal, .. } => literal.clone(),
        _ => None,
    })
}

/// The resolver errors whose message carries a suggestion: a field the
/// message renders that names a fix rather than the defect. The enumeration
/// test reads the resolver's source and fails when a variant with a
/// suggestion field is missing here.
pub const RESOLVE_SUGGESTION_VARIANTS: &[&str] = &["UnknownStdModule", "UnknownExportedName"];

/// The checker's counterpart of [`RESOLVE_SUGGESTION_VARIANTS`].
pub const TYPE_SUGGESTION_VARIANTS: &[&str] =
    &["UnknownField", "UnknownVariantPattern", "UnknownLiteralPattern"];

/// `err`'s message rendered with its suggestion cleared, or `None` when it
/// carries no suggestion and the message is its own subject.
///
/// The match names every variant, with no `_` arm, so a new variant cannot
/// compile until someone decides whether its message carries a suggestion.
fn resolve_subject(err: &ResolveError) -> Option<String> {
    use ResolveError as R;
    match err {
        R::UnknownStdModule { suggestion, .. } | R::UnknownExportedName { suggestion, .. } => {
            if suggestion.is_empty() {
                return None;
            }
            let mut bare = err.clone();
            if let R::UnknownStdModule { suggestion, .. } | R::UnknownExportedName { suggestion, .. } =
                &mut bare
            {
                suggestion.clear();
            }
            Some(bare.to_string())
        }
        R::DuplicateName { .. }
        | R::DuplicateLet { .. }
        | R::LetRebindsBinding { .. }
        | R::RelativeImport { .. }
        | R::ReservedModulePrefix { .. }
        | R::BarrelFile { .. }
        | R::UnresolvedName { .. }
        | R::UnresolvedModule { .. }
        | R::UnusedImport { .. }
        | R::UnusedBinding { .. }
        | R::UnreachableCode { .. }
        | R::DiscardedRead { .. }
        | R::ReservedWordName { .. }
        | R::ShadowedGlobalName { .. }
        | R::CompilerReservedName { .. }
        | R::PrimitiveUnionType { .. }
        | R::NoExportSurface { .. }
        | R::CircularBound { .. }
        | R::BannedImport { .. } => None,
    }
}

/// The checker's counterpart of [`resolve_subject`], under the same rule: no
/// `_` arm.
fn type_subject(err: &TypeError) -> Option<String> {
    use TypeError as T;
    match err {
        T::UnknownField { suggestion, .. }
        | T::UnknownVariantPattern { suggestion, .. }
        | T::UnknownLiteralPattern { suggestion, .. } => {
            suggestion.as_ref()?;
            let mut bare = err.clone();
            if let T::UnknownField { suggestion, .. }
            | T::UnknownVariantPattern { suggestion, .. }
            | T::UnknownLiteralPattern { suggestion, .. } = &mut bare
            {
                *suggestion = None;
            }
            Some(bare.to_string())
        }
        T::NonExhaustiveMatch { .. }
        | T::UnfinishedTodo { .. }
        | T::ImpossibleArm { .. }
        | T::QuestionOutsideResultFn { .. }
        | T::QuestionInLambda { .. }
        | T::QuestionWithoutWrittenReturn { .. }
        | T::QuestionOnNonResult { .. }
        | T::QuestionErrorTypeMismatch { .. }
        | T::TypeMismatch { .. }
        | T::IndexKeyMismatch { .. }
        | T::OwnedRequiresResourceType { .. }
        | T::MutAcrossAwait { .. }
        | T::OwnedNotConsumed { .. }
        | T::OwnedUsedAfterMove { .. }
        | T::NonExhaustiveArrayMatch { .. }
        | T::MemberOnUnion { .. }
        | T::StringKeyIndex { .. }
        | T::SpreadOfNonRecord { .. }
        | T::MapFieldAccess { .. }
        | T::ArgumentTypeMismatch { .. }
        | T::JsxSpreadCarriesKey { .. }
        | T::NameWrittenTwice { .. }
        | T::ChildrenGivenTwice { .. }
        | T::KeyOverwrittenBySpread { .. }
        | T::ArgumentCountMismatch { .. }
        | T::TypeArgumentCountMismatch { .. }
        | T::TypeArgumentBound { .. }
        | T::UncalledBuiltinMethod { .. }
        | T::MutateConst { .. }
        | T::MutateLoopBinding { .. }
        | T::MutateArmBinding { .. }
        | T::NonExhaustiveBoolMatch { .. }
        | T::NonExhaustiveValueMatch { .. }
        | T::UnseenMatchType { .. }
        | T::NonExhaustiveFieldMatch { .. }
        | T::NullableNested { .. }
        | T::NullableRead { .. }
        | T::FromOptionalArgument { .. }
        | T::SchemaNeedsPredicate { .. }
        | T::DeadCoalesce { .. }
        | T::NoOverlapComparison { .. }
        | T::UnorderedOperands { .. }
        | T::ArithmeticOperand { .. }
        | T::CircularTypeDecl { .. }
        | T::AbsentRead { .. }
        | T::OptionalChainOnTagged { .. }
        | T::CoalesceOnTagged { .. }
        | T::SqlFromRuntimeValue { .. }
        | T::PatternFromRuntimeValue { .. }
        | T::MarkupFromRuntimeValue { .. }
        | T::TemplateFromRuntimeValue { .. }
        | T::InvalidPattern { .. }
        | T::MutationOutsideMut { .. }
        | T::MutOnNonMutatingCall { .. }
        | T::AbsentBuiltinResult { .. }
        | T::TextOrderSort { .. }
        | T::BigIntOperator { .. }
        | T::EffectReturnsValue { .. }
        | T::HookCallOrder { .. }
        | T::HookIndexPastEnd { .. }
        | T::EmptyDrawRange { .. }
        | T::ReadOnlyFieldWrite { .. }
        | T::NonBoolOperand { .. }
        | T::UnknownTopUse { .. }
        | T::PatternOnMemberlessParam { .. }
        | T::BodyEndsWithoutValue { .. }
        | T::DeprecatedBuiltinMember { .. }
        | T::NoTextForm { .. }
        | T::TypeNameAsValue { .. }
        | T::RedactUnknownField { .. }
        | T::UnknownAnnotation { .. }
        | T::ComponentMultipleParams { .. }
        | T::ComponentParamNotRecord { .. }
        | T::OwnedAliased { .. }
        | T::UnreachableMatchArm { .. }
        | T::UselessMatchArm { .. }
        | T::NotProvablyWhole { .. }
        | T::ShadowedMatchArm { .. }
        | T::UnusedResult { .. }
        | T::AwaitOutsideAsyncFn { .. }
        | T::MatchArmProducesNoValue { .. }
        | T::DestructureUnproven { .. }
        | T::PatternNotRecord { .. }
        | T::RecordRemoveFiniteKey { .. }
        | T::CaseBind { .. }
        | T::PendingNotAwaited { .. }
        | T::AsyncCallbackIntoSyncVoid { .. }
        | T::TypeParameterPattern { .. } => None,
    }
}

/// A malformed `glyph` key (`E0116`, D74) as a structured diagnostic. It is
/// about `package.json`, not a module: `file` is the manifest's path from the
/// project root (`../package.json` under the `src/` layout `glyph init`
/// writes), `module` and `entity` are null, and the stage is `config`.
pub fn from_config_error(file: &str, source: &str, err: &glyph_resolver::ConfigError) -> Diagnostic {
    let mut d = Diagnostic::new(
        "package",
        source,
        err.span,
        err.code(),
        "error",
        "config",
        err.message.clone(),
        err.help.as_deref(),
        None,
        None,
    );
    d.file = file.to_string();
    d.module = None;
    d
}

pub fn from_emit_error(
    module_path: &str,
    source: &str,
    err: &EmitError,
    module: &glyph_ast::Module,
) -> Diagnostic {
    Diagnostic::new(
        module_path,
        source,
        err.span(),
        err.code(),
        "error",
        "emit",
        format!("{err}"),
        err.help().as_deref(),
        err.note(),
        entity_id(module_path, module, err.span().start),
    )
    // The emitter compares no two types and names no second declaration. The
    // one type it does hold is the field type E0304 refuses to validate.
    .with_facts(None, err.actual().map(str::to_string), None, None, None, None)
}

/// The `module::name` identity of the top-level declaration enclosing byte
/// `offset`, in the same spelling `glyph_variants` reports for a match site
/// over the same declaration (see `glyph-lsp/src/mcp.rs`'s `render_key`).
/// `None` when no top-level declaration contains the offset (a diagnostic on
/// the `module` line itself, or on an import).
///
/// The walk itself is `enclosing_decl_name`, the one copy of the attribution
/// rule. Only the module half is assembled here, because only the caller knows
/// the root it is counted from: `module_path` arrives already stripped of the
/// project's `src` root by `build::derive_module_path` (G180), and by
/// `module_key` on the MCP side.
///
/// Without this, an agent acting on a diagnostic has to re-derive "which
/// function is this" from a line number, and a line number shifts under every
/// unrelated edit above the site, exactly the identity-loss problem the
/// `module::name` convention exists to prevent elsewhere.
pub fn entity_id(module_path: &str, module: &glyph_ast::Module, offset: u32) -> Option<String> {
    crate::enclosing_decl_name(module, offset).map(|name| format!("{module_path}::{name}"))
}

/// Map each `ResolveError` variant to the stage tag the diagnostic is reported
/// under. Stages let the reader tell a collect-time issue (a duplicate name)
/// from a resolve-time one (an unresolved name) from an import-time one (an
/// unknown export), and the advisory lint tier from all three.
///
/// One table, read by the JSON shape above and by the ariadne renderer in
/// `glyph-cli`, because a diagnostic that says `resolve` in the terminal and
/// `collect` in the JSON is two answers about one error.
pub fn stage_label_for(err: &ResolveError) -> &'static str {
    match err {
        ResolveError::DuplicateName { .. } => "collect",
        ResolveError::DuplicateLet { .. } => "resolve",
        ResolveError::LetRebindsBinding { .. } => "resolve",
        ResolveError::RelativeImport { .. } => "collect",
        ResolveError::BarrelFile { .. } => "collect",
        ResolveError::ReservedModulePrefix { .. } => "collect",
        ResolveError::UnknownExportedName { .. } => "import",
        ResolveError::UnresolvedName { .. } => "resolve",
        ResolveError::UnresolvedModule { .. } => "import",
        ResolveError::UnknownStdModule { .. } => "import",
        ResolveError::UnusedImport { .. } => "lint",
        ResolveError::UnusedBinding { .. } => "lint",
        ResolveError::UnreachableCode { .. } => "lint",
        ResolveError::DiscardedRead { .. } => "lint",
        ResolveError::ReservedWordName { .. } => "collect",
        ResolveError::ShadowedGlobalName { .. } => "collect",
        ResolveError::CompilerReservedName { .. } => "collect",
        ResolveError::PrimitiveUnionType { .. } => "collect",
        ResolveError::NoExportSurface { .. } => "lint",
        ResolveError::CircularBound { .. } => "resolve",
        ResolveError::BannedImport { .. } => "import",
    }
}

/// The project scan every emitted module needs, over `entries` (module path and
/// file), read out of the database the project is loaded into.
///
/// The checker's results go in beside the ASTs: E0304 on an imported record is
/// that record's own module's verdict (G210), decided with that module's own
/// resolution. The queries are memoized, so a module nothing changed in is a
/// memo read here and again in the per-module pass after it.
///
/// One builder for every surface that runs the emitter over a project
/// database: `glyph check`, the `glyph_diagnostics` tool and the language
/// server. Three hand-built copies of this is how one of them would come to
/// miss the checker's results and lose E0304 on imports again.
pub fn project_tables(db: &dyn Db, entries: &[(&str, SourceFile)]) -> ProjectTables {
    let parsed: Vec<glyph_db::ParsedModule> = entries
        .iter()
        .map(|(_, f)| glyph_db::parse_module(db, *f))
        .collect();
    let resolved: Vec<glyph_db::Resolved> = entries
        .iter()
        .map(|(_, f)| glyph_db::resolve(db, *f))
        .collect();
    let types: Vec<glyph_db::Types> = entries
        .iter()
        .map(|(_, f)| glyph_db::type_map(db, *f))
        .collect();
    let decls: Vec<glyph_db::SalsaDeclTy> = entries
        .iter()
        .map(|(_, f)| glyph_db::SalsaDeclTy::new(db, *f))
        .collect();
    ProjectTables::from_modules(
        entries.iter().enumerate().map(|(i, (module_path, _))| glyph_emit::ProjectModule {
            module_path,
            ast: parsed[i].module(),
            checked: resolved[i].resolved().map(|r| glyph_emit::CheckedModule {
                resolved: r,
                types: types[i].type_map(),
                decls: &decls[i],
            }),
        }),
        db.prelude(),
    )
}

/// Every diagnostic one file of a project produces, in the order and under the
/// stage tags `glyph check --json` reports them, read out of the incremental
/// database the project is already loaded into.
///
/// `module_path` is the file's module half, counted from its own project root
/// (D41), and it is what `file` and `entity` are spelled with. `tables` is the
/// project scan every emitted module needs, built once by the caller from the
/// same file set.
///
/// The order is the compiler's: parse, then the symbol table, then imports,
/// then resolution, then types, then the advisory lints, then the emitter.
/// The lints run when the front end (parse, symbols, imports, resolution)
/// produced no error, whatever the type errors: they read the resolution map
/// and nothing the checker decides, so a complete resolution is all they
/// need (G313, record 88). The emitter runs only on a file with no error at
/// all, because it is not hardened for an ill-typed program (G322). That is
/// `glyph build`'s rule, and this list is held to it by a gate that runs both
/// surfaces on one project (`crates/glyph-cli/tests/agent_loop.rs`).
///
/// Two things `glyph check` does are not done here, both because they need
/// something outside the compiler:
///
/// - `tsc`. It runs over emitted TypeScript on disk, and this reads a project
///   without writing one.
/// - The missing-local-module check (`E0104`). Telling a mistyped sibling
///   import from an installed npm package needs the build's view of
///   `node_modules` and `package.json`; with no such view the resolver's own
///   answer is `Unknown`, and `Unknown` reports nothing.
pub fn project_file_diagnostics(
    db: &dyn Db,
    file: SourceFile,
    module_path: &str,
    tables: &ProjectTables,
    policy: &ImportPolicy,
) -> Vec<Diagnostic> {
    project_file_diagnostics_through(db, file, module_path, tables, policy, Stages::All)
}

/// How far down the pipeline [`project_file_diagnostics_through`] goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stages {
    /// Parse, symbols, imports, resolution, types and the lint tier: every
    /// stage before the emitter.
    FrontEnd,
    /// The front end and then the emitter: `glyph check`'s list without `tsc`.
    All,
}

/// [`project_file_diagnostics`], stopped before the emitter when `stages` is
/// [`Stages::FrontEnd`].
///
/// One function with a stopping point rather than a second assembly, so the
/// front-end list is by construction a prefix of the full one: the emitter is
/// the last stage and only ever appends. The language server publishes the
/// front end on every keystroke and the full list once typing pauses (G295),
/// and the two cannot disagree about anything but the emitter's refusals.
pub fn project_file_diagnostics_through(
    db: &dyn Db,
    file: SourceFile,
    module_path: &str,
    tables: &ProjectTables,
    policy: &ImportPolicy,
    stages: Stages,
) -> Vec<Diagnostic> {
    project_file_diagnostics_staged(db, file, module_path, tables, policy, stages).0
}

/// The stages of the pipeline that ran on one file, in pipeline order, as the
/// `glyph/applyEdit` verdicts spell them: `front` (parse, symbols, imports,
/// resolution and types, which always run as far as the parse lets them),
/// `lints` and `emit`.
///
/// A list that stops short says what a clean answer did not cover: on a file
/// with a type error the emitter did not run, so an edit there cannot be
/// shown to introduce no emitter refusal (G313, record 88).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StagesRan {
    pub lints: bool,
    pub emit: bool,
}

impl StagesRan {
    /// The stage names, in pipeline order.
    pub fn names(self) -> Vec<&'static str> {
        let mut out = vec!["front"];
        if self.lints {
            out.push("lints");
        }
        if self.emit {
            out.push("emit");
        }
        out
    }
}

/// [`project_file_diagnostics_through`], and which stages ran.
pub fn project_file_diagnostics_staged(
    db: &dyn Db,
    file: SourceFile,
    module_path: &str,
    tables: &ProjectTables,
    policy: &ImportPolicy,
    stages: Stages,
) -> (Vec<Diagnostic>, StagesRan) {
    let mut ran = StagesRan::default();
    let source = file.source_text(db).clone();
    let mut out = Vec::new();

    let parsed = glyph_db::parse_module(db, file);
    let Some(ast) = parsed.module() else {
        // Downstream queries degrade to empty on a parse failure, so reporting
        // them would pile up cascade errors under one real one.
        if let Some(err) = parsed.error() {
            out.push(from_parse_error(module_path, &source, err));
        }
        return (out, ran);
    };

    // Right after the parse, so it is in the front end's list on every
    // keystroke and does not wait on the checker. A warning, so it hides
    // nothing below it.
    if let Some(r) = glyph_db::format_refusal(db, file) {
        out.push(from_format_refusal(module_path, &source, &r, ast));
    }
    // A test annotation inside a `///` comment (E0405, G885): a warning
    // beside the format refusal, since it is a fact about comments too.
    for t in &commented_tests(&source) {
        out.push(from_commented_test(module_path, &source, t, ast));
    }

    let symbols = glyph_db::module_symbols(db, file);
    for e in symbols.errors() {
        out.push(from_resolve_error(module_path, &source, e, ast));
    }

    // A banned import (E0115, D74), in the import stage where an unresolved
    // one is reported, and in place of the E0104 a missing std module would
    // also get.
    for e in &glyph_resolver::verify_banned_imports(ast, &source, module_path, policy) {
        out.push(from_resolve_error(module_path, &source, e, ast));
    }
    let imports = glyph_resolver::drop_superseded_by_ban(
        glyph_db::import_diagnostics(db, file).errors().to_vec(),
        ast,
        module_path,
        policy,
    );
    for e in &imports {
        out.push(from_resolve_error(module_path, &source, e, ast));
    }

    // When collection failed, `resolve` hands back the collect errors verbatim,
    // so reporting them again doubles every duplicate-name and reserved-word
    // diagnostic.
    let resolved = glyph_db::resolve(db, file);
    if symbols.errors().is_empty() {
        for e in resolved.errors() {
            out.push(from_resolve_error(module_path, &source, e, ast));
        }
    }

    // Warnings do not block the tiers below; errors do. Which errors block
    // which tier is settled here, before the checker's are added.
    let front_failed = out.iter().any(|d| d.severity == "error");

    let types = glyph_db::type_map(db, file);
    for e in types.errors() {
        out.push(from_type_error(module_path, &source, e, ast));
    }

    if front_failed {
        return (out, ran);
    }
    let Some(resolution) = resolved.resolved() else {
        return (out, ran);
    };

    // The advisory tier: warnings that surface but never block emission.
    // Computed on a module whose front end produced no error, so the
    // resolution map is complete and a used binding cannot be mistaken for a
    // dead one. A type error does not stop it: the lints read the resolution
    // map and nothing the checker decides (G313, record 88).
    ran.lints = true;
    for e in glyph_resolver::module_lints(ast, resolution) {
        out.push(from_resolve_error(module_path, &source, &e, ast));
    }
    if let Some(e) =
        glyph_resolver::no_export_surface_lint(ast, tables.is_imported_anywhere(module_path))
    {
        out.push(from_resolve_error(module_path, &source, &e, ast));
    }

    // The emitter runs only on a file with no error at all: it is not
    // hardened for an ill-typed program, and running it on one turns a type
    // error into cascades and crashes (G322).
    if stages == Stages::FrontEnd
        || out.iter().any(|d| d.severity == "error")
    {
        return (out, ran);
    }

    // The emitter refuses some programs the checker accepts (a `?` in a
    // position it cannot hoist out of, two match arms that lower to one
    // `case`). Those are errors of `glyph check`, so they are errors here; the
    // emitted TypeScript itself is thrown away.
    let decls = glyph_db::SalsaDeclTy::new(db, file);
    let ctx = tables.emit_context(module_path, &decls);
    ran.emit = true;
    if let Err(e) = glyph_emit::emit_module_mapped(
        ast,
        resolution,
        types.type_map(),
        db.prelude(),
        ctx,
    ) {
        out.push(from_emit_error(module_path, &source, &e, ast));
    }

    (out, ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A query that names another module's file spells it from the
    /// diagnostic's own path, under the same root and in the same form, and
    /// names none when the path does not end in the module's own path.
    #[test]
    fn a_next_query_spells_other_files_from_this_one() {
        let union = NextSubject::MatchSites {
            module: Some("db/catalog".to_string()),
            name: "Row".to_string(),
        };
        let q = union.query("src/main.glyph", "main").expect("spelled");
        assert_eq!(q.command, "glyph query variants --path src/db/catalog.glyph --name Row");
        assert_eq!(q.tool, "glyph_variants");
        assert_eq!(q.arguments, serde_json::json!({ "path": "src/db/catalog.glyph", "name": "Row" }));
        let q = union.query("/abs/p/src/a/b.glyph", "a/b").expect("spelled");
        assert_eq!(q.arguments["path"], "/abs/p/src/db/catalog.glyph");
        assert!(union.query("elsewhere.glyph", "main").is_none(), "a guessed path is not runnable");

        // A builtin union is asked of this file, which names it.
        let builtin = NextSubject::MatchSites { module: None, name: "Result".to_string() };
        assert_eq!(builtin.query("x.glyph", "x").unwrap().arguments["path"], "x.glyph");
    }

    /// The command and the arguments come from one list, and an impact
    /// query's `change` is the object the tool reads.
    #[test]
    fn a_next_query_command_and_arguments_agree() {
        let q = NextSubject::DeclaredType { module: "shapes".to_string(), name: "area".to_string() }
            .query("main.glyph", "main")
            .unwrap();
        assert_eq!(
            q.command,
            "glyph query impact --entity shapes::area --change change_signature_type --path main.glyph"
        );
        assert_eq!(q.arguments["change"], serde_json::json!({ "kind": "change_signature_type" }));
        let q = NextSubject::ConstReaders { module: "cfg".to_string(), name: "LIMIT".to_string() }
            .query("src/main.glyph", "main")
            .unwrap();
        assert_eq!(q.command, "glyph query references --path src/cfg.glyph --name LIMIT");
        // A path with a space is one shell word.
        let q = NextSubject::Modules.query("my app/main.glyph", "main").unwrap();
        assert_eq!(q.command, "glyph query map --path 'my app/main.glyph'");
        assert_eq!(q.arguments["path"], "my app/main.glyph");
        assert!(q.line().starts_with("next: `glyph query map"));
    }

    /// Which diagnostics carry a next query, read off the checker's own
    /// errors: a `let` annotation names none, a const and a function's return
    /// do, and a field typo on a declared record does.
    #[test]
    fn the_checker_errors_that_name_a_next_query() {
        let src = "module main\n\n\
                   type User = { name: string }\n\n\
                   const LIMIT: number = \"ten\"\n\n\
                   fn label(n: number) -> string {\n  return n\n}\n\n\
                   fn show(u: User) -> string {\n  u.nmae\n}\n\n\
                   pub fn main() -> number {\n  let s: string = 1\n  return 0\n}\n";
        let next: Vec<(String, Option<String>)> = diagnostics_of("main", src)
            .into_iter()
            .map(|d| {
                let d = d.with_next_at("main.glyph");
                (d.code.clone(), d.next.map(|n| n.command))
            })
            .collect();
        assert!(
            next.contains(&("E0204".to_string(), Some("glyph query references --path main.glyph --name LIMIT".to_string()))),
            "{next:?}"
        );
        assert!(
            next.contains(&(
                "E0204".to_string(),
                Some("glyph query impact --entity main::label --change change_signature_type --path main.glyph".to_string())
            )),
            "{next:?}"
        );
        assert!(
            next.contains(&("E0210".to_string(), Some("glyph query symbol --entity main::User --path main.glyph".to_string()))),
            "{next:?}"
        );
        assert!(next.contains(&("E0204".to_string(), None)), "the `let` names a query: {next:?}");
    }

    #[test]
    fn pos_of_computes_line_and_col() {
        let src = "abc\ndef\nghij";
        // offset 0 -> 1:1
        let p = pos_of(src, 0);
        assert_eq!((p.line, p.col), (1, 1));
        // offset of 'e' (index 5) -> line 2, col 2
        let p = pos_of(src, 5);
        assert_eq!((p.line, p.col), (2, 2));
        // offset of 'g' (index 8) -> line 3, col 1
        let p = pos_of(src, 8);
        assert_eq!((p.line, p.col), (3, 1));
    }

    /// Regression guard for the has_catch_all bug shape (0.1.107): a
    /// diagnostic on a non-exhaustive match must be attributable to the exact
    /// function it sits in, not just "the file", so an agent can act on a
    /// batch of these without re-parsing every site to find out which
    /// function each line number currently belongs to. The identity must also
    /// agree with what `glyph_variants` reports for the same declaration
    /// (`module::name`), so the two answers can be cross-referenced.
    #[test]
    fn entity_id_names_the_enclosing_declaration() {
        let src = "module main\n\n\
            fn describe_exhaustive(s: string) -> string {\n    s\n}\n\n\
            fn describe_catchall(s: string) -> string {\n    s\n}\n";
        let module = glyph_parser::parse(src).expect("fixture parses");

        let exhaustive_offset = src.find("describe_exhaustive").unwrap() as u32;
        assert_eq!(
            entity_id("main", &module, exhaustive_offset),
            Some("main::describe_exhaustive".to_string())
        );

        // A second declaration in the same file must not be misattributed to
        // the first just because it comes later.
        let catchall_offset = src.find("describe_catchall").unwrap() as u32;
        assert_eq!(
            entity_id("main", &module, catchall_offset),
            Some("main::describe_catchall".to_string())
        );

        // An offset before any declaration (the `module` line) names nothing.
        assert_eq!(entity_id("main", &module, 0), None);
    }

    /// G184: absence has one spelling. `entity` is always present, as an
    /// explicit `null` when the diagnostic has no enclosing declaration to
    /// name, so a consumer of `glyph check --json` and of the
    /// `glyph_diagnostics` MCP tool can read the field the same way instead of
    /// testing for a missing key on one surface and a null on the other.
    #[test]
    fn an_absent_entity_is_an_explicit_null() {
        let d = Diagnostic::new(
            "main.glyph",
            "module main\n",
            Span::new(0, 6),
            "E0200",
            "error",
            "typecheck",
            "boom".to_string(),
            None,
            None,
            None,
        );
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"entity\":null"), "{json}");
        let back: Diagnostic = serde_json::from_str(&json).unwrap();
        assert_eq!(back.entity, None);

        // A cached build written before the key existed still reads back:
        // `glyph run` keeps a build's diagnostics beside its output in this
        // shape, and an old cache must not become unreadable.
        let old = r#"{"code":"E0200","severity":"error","message":"boom","file":"main.glyph","range":{"start":{"line":1,"col":1,"offset":0},"end":{"line":1,"col":7,"offset":6}},"stage":"typecheck"}"#;
        let parsed: Diagnostic = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.entity, None);
    }

    #[test]
    fn serializes_without_empty_optionals() {
        let d = Diagnostic::new(
            "main.glyph",
            "module main\n",
            Span::new(0, 6),
            "E0200",
            "error",
            "typecheck",
            "boom".to_string(),
            None,
            None,
            None,
        );
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"code\":\"E0200\""), "{json}");
        assert!(json.contains("\"severity\":\"error\""), "{json}");
        assert!(!json.contains("help"), "no help key when None: {json}");
    }

    /// G181: an annotation's text sits in the gap between two declaration
    /// spans. `parse_annotations` runs before the keyword and every `Decl`
    /// span starts *at* the keyword, so a containment walk over top-level
    /// items matches nothing for an offset inside `@puer`. Both annotation
    /// diagnostics are emitted while the checker holds the declaration by
    /// reference, so the relation is known at the emission site; dropping it
    /// would make the answer read as "there is no declaration here", which is
    /// the one thing the exact-or-absent rule forbids.
    #[test]
    fn entity_names_the_declaration_an_annotation_decorates() {
        let src = "module main\n\n\
            @puer\n\
            fn f() -> number {\n    return 1\n}\n\n\
            @redact fields: [emial]\n\
            type Account = {\n    email: string,\n}\n";
        let module = glyph_parser::parse(src).expect("fixture parses");
        let symbols = glyph_resolver::collect_module_symbols(&module).expect("symbols collect");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _) = glyph_resolver::resolve_module(&module, symbols, &prelude);
        let (_types, errors) = glyph_typechecker::assign_types(&module, &resolved, &prelude);

        let unknown = errors
            .iter()
            .find(|e| e.code() == "E0221")
            .expect("E0221 emitted");
        assert_eq!(
            from_type_error("main", src, unknown, &module).entity.as_deref(),
            Some("main::f"),
            "an unknown annotation belongs to the declaration it decorates"
        );

        let redact = errors
            .iter()
            .find(|e| e.code() == "E0219")
            .expect("E0219 emitted");
        assert_eq!(
            from_type_error("main", src, redact, &module).entity.as_deref(),
            Some("main::Account"),
            "a bad `@redact` field belongs to the type it decorates"
        );
    }

    /// G195: the loop that repairs a non-exhaustive match is grep-free at
    /// every hop but the first. An agent gets E0200, and to ask which other
    /// sites match on the same union it needs the union's name and the
    /// variants it is missing. Both were in the sentence and nowhere else, so
    /// the only way out was a regex over prose the compiler is free to
    /// rewrite. Both are fields now, and the sentence is untouched.
    #[test]
    fn a_non_exhaustive_match_carries_its_union_and_its_missing_variants() {
        let src = "module billing\n\n\
            type PaymentResult =\n  | Settled\n  | Failed\n  | Pending\n\n\
            fn settle(r: PaymentResult) -> string {\n\
            \x20 return match r {\n    Settled => \"s\",\n    Failed => \"f\",\n  }\n\
            }\n";
        let d = e0200_of("billing", src);

        let union = d.union.as_ref().expect("E0200 names a union");
        assert_eq!(union.kind, "declaration");
        assert_eq!(union.name, "PaymentResult");
        assert_eq!(union.module.as_deref(), Some("billing"));
        assert_eq!(union.declaration.as_deref(), Some("billing::PaymentResult"));
        assert_eq!(d.missing_variants.as_deref(), Some(["Pending".to_string()].as_slice()));

        // The message is what it always was. This adds fields beside it.
        assert_eq!(
            d.message,
            "non-exhaustive match on `PaymentResult`: missing variants `Pending`"
        );
    }

    /// One declaration, one spelling. The union's module half and the
    /// enclosing declaration's are counted from the same root inside one
    /// diagnostic, which is the whole point of leaving the local module to the
    /// surface rather than taking the file's own `module` header (G172).
    #[test]
    fn the_union_and_the_entity_are_counted_from_the_same_root() {
        let src = "module billing\n\n\
            type PaymentResult =\n  | Settled\n  | Pending\n\n\
            fn settle(r: PaymentResult) -> string {\n\
            \x20 return match r {\n    Settled => \"s\",\n  }\n\
            }\n";
        // The module half `glyph build` passes is the project-relative path,
        // not the file's own header, and both halves of the diagnostic have to
        // use it.
        let d = e0200_of("app/billing", src);
        assert_eq!(d.entity.as_deref(), Some("app/billing::settle"));
        assert_eq!(
            d.union.as_ref().unwrap().declaration.as_deref(),
            Some("app/billing::PaymentResult")
        );
    }

    /// A prelude union is keyed by the stdlib module that declares it (G231),
    /// so `cause` and `union.declaration` are `std/result::Result` and an
    /// agent has a next call to make. `kind` stays `builtin` because it still
    /// answers the question that follows, which is whether this project can
    /// add a variant to it.
    #[test]
    fn a_prelude_unions_gap_keys_under_its_stdlib_module() {
        let src = "module app\n\n\
            import std/result { Ok, Err }\n\n\
            fn f(r: Result<number, string>) -> number {\n\
            \x20 return match r {\n    Ok(n) => n,\n  }\n\
            }\n";
        let d = e0200_of("app", src);
        let union = d.union.as_ref().expect("E0200 names a union");
        assert_eq!(union.kind, "builtin");
        assert_eq!(union.name, "Result");
        assert_eq!(union.module.as_deref(), Some("std/result"));
        assert_eq!(union.declaration.as_deref(), Some("std/result::Result"));
        assert_eq!(d.missing_variants.as_deref(), Some(["Err".to_string()].as_slice()));
    }

    /// Absence has one spelling, and it means absence of a relation rather
    /// than "the analysis stopped here". A diagnostic about no union carries
    /// an explicit null for both fields, so a consumer reads them the same way
    /// it reads `entity` (G184), and a cache written before the keys existed
    /// still loads.
    #[test]
    fn a_diagnostic_about_no_union_says_so_explicitly() {
        let d = Diagnostic::new(
            "main.glyph",
            "module main\n",
            Span::new(0, 6),
            "E0210",
            "error",
            "typecheck",
            "boom".to_string(),
            None,
            None,
            None,
        );
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains("\"union\":null"), "{json}");
        assert!(json.contains("\"missing_variants\":null"), "{json}");

        let old = r#"{"code":"E0200","severity":"error","message":"boom","file":"main.glyph","range":{"start":{"line":1,"col":1,"offset":0},"end":{"line":1,"col":7,"offset":6}},"stage":"typecheck","entity":null}"#;
        let parsed: Diagnostic = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.union, None);
        assert_eq!(parsed.missing_variants, None);
    }

    /// G220: the file field is a path, and the module key is beside it.
    ///
    /// It used to be the module name alone (`"main"`), which is not a path and
    /// which an agent could not open. Both surfaces derive it from the module
    /// half they already agree on, so there is one spelling.
    #[test]
    fn the_file_field_is_a_path_and_the_module_is_beside_it() {
        let d = Diagnostic::new(
            "queries/report",
            "module queries/report\n",
            Span::new(0, 6),
            "E0200",
            "error",
            "typecheck",
            "boom".to_string(),
            None,
            None,
            None,
        );
        assert_eq!(d.file, "queries/report.glyph");
        assert_eq!(d.module.as_deref(), Some("queries/report"));
    }

    /// G220: the JSON says where the code's explanation is. The terminal
    /// renderer has printed the pointer under every Glyph diagnostic for a
    /// long time and the JSON stopped before it, so the machine-facing surface
    /// was the one that did not say. A `tsc` passthrough code has no Glyph
    /// documentation and carries an explicit null rather than a dead link.
    #[test]
    fn a_glyph_code_carries_its_explain_pointer_and_a_tsc_code_does_not() {
        let p = explain_pointer("E0200").expect("a Glyph code has an explanation");
        assert_eq!(p.command, "glyph --explain E0200");
        assert_eq!(
            p.docs,
            "https://github.com/chadetov/glyph/blob/main/docs/error-codes.md#e0200"
        );
        assert_eq!(explain_pointer("TS2339"), None);
    }

    /// G220, the inventory as a gate. One row per code whose error variant
    /// carries a fact by name, and the fields that fact has to arrive under.
    ///
    /// Before this, every one of these was flattened into the message by
    /// `Diagnostic::new` and read back, if at all, by a regex over prose the
    /// compiler is free to rewrite. A row here fails if a field goes back to
    /// null, which is what would happen if a construction site were added
    /// without the fact the others carry.
    #[test]
    fn every_code_that_carries_a_fact_carries_it_as_a_field() {
        struct Row {
            code: &'static str,
            src: &'static str,
            /// The fields that must be non-null on this code's diagnostic.
            fields: &'static [&'static str],
        }
        let rows = [
            Row {
                code: "E0204",
                src: "module main\n\nfn main() -> number {\n  let x: string = 1\n  return 0\n}\n",
                fields: &["expected", "actual"],
            },
            Row {
                code: "E0211",
                src: "module main\n\nfn shout(s: string) -> string {\n  return s\n}\n\n\
                       fn main() -> number {\n  let out = shout(1)\n  return 0\n}\n",
                fields: &["expected", "actual"],
            },
            // G232's object literal against a declared record, missing a
            // required field: the names arrive under `missing_fields`.
            Row {
                code: "E0204",
                src: "module main\n\ntype User = {\n  name: string,\n  age: number,\n}\n\n\
                       fn make() -> User {\n  return { name: \"a\" }\n}\n",
                fields: &["expected", "actual", "missing_fields"],
            },
            Row {
                code: "E0211",
                src: "module main\n\ntype User = {\n  name: string,\n  age: number,\n}\n\n\
                       fn age_of(u: User) -> number {\n  return u.age\n}\n\n\
                       fn main() -> number {\n  return age_of({ name: \"a\" })\n}\n",
                fields: &["expected", "actual", "missing_fields"],
            },
            Row {
                code: "E0202",
                src: "module main\n\nfn f() -> Result<number, string> {\n  let n = 1?\n  return Ok(n)\n}\n",
                fields: &["actual"],
            },
            Row {
                code: "E0210",
                src: "module main\n\ntype Order = {\n  id: string,\n  total: number,\n}\n\n\
                       fn f(o: Order) -> number {\n  return o.totl\n}\n",
                fields: &["alternatives", "cause"],
            },
            Row {
                code: "E0200",
                src: "module main\n\ntype Feed =\n  | A\n  | B\n  | C\n\n\
                       fn f(x: Feed) -> number {\n  return match x {\n    A => 1,\n  }\n}\n",
                fields: &["cause", "related", "missing_variants"],
            },
            Row {
                code: "E0220",
                src: "module main\n\ntype Feed =\n  | Loading\n  | Loaded\n\n\
                       fn f(x: Feed) -> number {\n  return match x {\n    Loading => 1,\n    Loadd => 2,\n  }\n}\n",
                fields: &["alternatives"],
            },
        ];

        for row in &rows {
            let d = diagnostic_of("main", row.src, row.code);
            let json = serde_json::to_value(&d).expect("a diagnostic serializes");
            for field in row.fields {
                assert!(
                    !json[field].is_null(),
                    "{}: `{field}` is null; the variant carries it by name\n{json:#}",
                    row.code,
                );
            }
        }
    }

    /// The other half of the same rule: a stage that holds none of these facts
    /// says so with explicit nulls rather than with missing keys, so one
    /// consumer reads absence one way across every code (G184).
    #[test]
    fn a_code_with_no_structured_facts_says_so_explicitly() {
        let err = glyph_parser::parse("module main\npub fn f(\n").expect_err("fails to parse");
        let d = from_parse_error("main", "module main\npub fn f(\n", &err);
        let json = serde_json::to_string(&d).expect("serializes");
        for field in [
            "expected",
            "actual",
            "cause",
            "alternatives",
            "alternatives_kind",
            "related",
            "missing_fields",
        ] {
            assert!(json.contains(&format!("\"{field}\":null")), "{field}: {json}");
        }
        // The pointer is still there: a parse error has an explanation too.
        assert!(d.explain.is_some());
    }

    /// The exact values, not just their presence, for the two the audit
    /// opened on. `cause` is the symbol at fault and `entity` is where to
    /// look, and they are different strings.
    #[test]
    fn the_cause_is_the_symbol_at_fault_and_not_the_enclosing_declaration() {
        let src = "module main\n\ntype Order = {\n  id: string,\n  total: number,\n}\n\n\
                   fn total_of(o: Order) -> number {\n  return o.totl\n}\n";
        let d = diagnostic_of("main", src, "E0210");
        assert_eq!(d.entity.as_deref(), Some("main::total_of"));
        assert_eq!(d.cause.as_deref(), Some("main::Order"));
        assert_eq!(
            d.alternatives.as_deref(),
            Some(["id".to_string(), "total".to_string()].as_slice())
        );
    }

    /// A record refused for the fields it lacks lists them, in the declared
    /// record's order and unquoted, and says them in the sentence. A mismatch
    /// that is not about a missing field carries an explicit `null`: the same
    /// code, a different fact.
    #[test]
    fn a_record_missing_fields_lists_them_and_any_other_mismatch_says_null() {
        let src = "module main\n\ntype User = {\n  name: string,\n  age: number,\n  email: string,\n}\n\n\
                   fn make() -> User {\n  return { name: \"a\" }\n}\n";
        let d = diagnostic_of("main", src, "E0204");
        assert_eq!(
            d.missing_fields.as_deref(),
            Some(["age".to_string(), "email".to_string()].as_slice())
        );
        assert_eq!(
            d.message,
            "type mismatch: expected `User`, found `{ name: string }`: missing fields `age`, `email`"
        );

        let one = "module main\n\ntype User = {\n  name: string,\n  age: number,\n}\n\n\
                   fn make() -> User {\n  return { name: \"a\" }\n}\n";
        let d = diagnostic_of("main", one, "E0204");
        assert_eq!(
            d.message,
            "type mismatch: expected `User`, found `{ name: string }`: missing field `age`"
        );

        let other = "module main\n\nfn f() -> number {\n  let x: string = 1\n  return 0\n}\n";
        let d = diagnostic_of("main", other, "E0204");
        assert_eq!(d.missing_fields, None);
        let json = serde_json::to_string(&d).expect("serializes");
        assert!(json.contains("\"missing_fields\":null"), "{json}");
    }

    /// A tagged union accepts a finite set the checker holds, so a mismatch
    /// against one lists it. "expected `OrderStatus`, found `string`" says what
    /// is wrong and not what to write; the variant names are what gets written,
    /// and the checker resolved the declaration to decide the mismatch in the
    /// first place (G220).
    ///
    /// The annotated `let` and the call argument go through one
    /// `accepted_values`, so they cannot answer differently.
    #[test]
    fn a_union_mismatch_lists_the_variants_it_accepts() {
        let src = "module main\n\ntype OrderStatus =\n  | Pending\n  | Paid\n\n\
                   fn takes(s: OrderStatus) -> number {\n\
                   \x20 return match s {\n    Pending => 1,\n    Paid => 2,\n  }\n}\n\n\
                   fn f() -> number {\n  let m: OrderStatus = \"pending\"\n\
                   \x20 return takes(\"pending\")\n}\n";
        let accepted = ["Pending".to_string(), "Paid".to_string()];

        let annotated = diagnostic_of("main", src, "E0204");
        assert_eq!(annotated.expected.as_deref(), Some("OrderStatus"));
        assert_eq!(annotated.actual.as_deref(), Some("string"));
        assert_eq!(annotated.alternatives.as_deref(), Some(accepted.as_slice()));

        let argument = diagnostic_of("main", src, "E0211");
        assert_eq!(argument.alternatives.as_deref(), Some(accepted.as_slice()));
    }

    /// `alternatives` says what kind of name it lists, because four kinds
    /// arrive under the one key and the wire cannot tell them apart: a
    /// record's fields, a union's variant names, a string-literal union's
    /// contents. `["Paid"]` and `["read"]` are both lists of bare identifiers,
    /// and writing one means putting quotes round it while writing the other
    /// means not. The kind is set where the list is built.
    ///
    /// The module-graph kind, `exports`, needs two modules and is pinned in
    /// `glyph-cli/tests/check_agent.rs`.
    #[test]
    fn alternatives_says_what_kind_of_name_it_lists() {
        let record = "module main\n\ntype Order = {\n  id: string,\n  total: number,\n}\n\n\
                      fn f(o: Order) -> number {\n  return o.totl\n}\n";
        let tagged = "module main\n\ntype OrderStatus =\n  | Pending\n  | Paid\n\n\
                      fn f() -> number {\n  let m: OrderStatus = \"pending\"\n  return 0\n}\n";
        let literal = "module main\n\ntype Mode = \"read\" | \"write\"\n\n\
                       fn f() -> number {\n  let m: Mode = \"rw\"\n  return 0\n}\n";
        let pattern = "module main\n\ntype Feed =\n  | Loading\n  | Loaded\n\n\
                       fn f(x: Feed) -> number {\n  return match x {\n    Loading => 1,\n\
                       \x20   Loadd => 2,\n  }\n}\n";
        // An inline literal set is declared nowhere, so no tool describes it;
        // the kind is the only thing that says how to write one of its values.
        let inline = "module main\n\nfn f() -> number {\n\
                      \x20 let m: \"read\" | \"write\" = \"rw\"\n  return 0\n}\n";
        // An array's members are not a record's fields: there is no
        // declaration to add one to, and the kind says so (G288).
        let member = "module main\n\nfn f(xs: Array<string>) -> number {\n  return xs.lenght\n}\n";

        for (src, code, kind) in [
            (record, "E0210", "fields"),
            (tagged, "E0204", "variants"),
            (literal, "E0204", "literals"),
            (pattern, "E0220", "variants"),
            (inline, "E0204", "literals"),
            (member, "E0210", "members"),
        ] {
            let d = diagnostic_of("main", src, code);
            assert!(
                d.alternatives.is_some(),
                "{code}: the fixture is meant to carry a list"
            );
            assert_eq!(
                d.alternatives_kind.as_deref(),
                Some(kind),
                "{code}: {:?}",
                d.alternatives
            );
        }
    }

    /// The two keys are one fact, so they are absent together. A diagnostic
    /// with a list and no kind would leave a consumer back where it started,
    /// and a kind with no list would name the kind of nothing.
    #[test]
    fn the_kind_is_present_exactly_when_the_list_is() {
        let sources = [
            "module main\n\nfn f() -> number {\n  let x: string = 1\n  return 0\n}\n",
            "module main\n\ntype Order = {\n  id: string,\n}\n\n\
             fn f(o: Order) -> number {\n  return o.totl\n}\n",
            "module main\n\ntype Feed =\n  | A\n  | B\n\n\
             fn f(x: Feed) -> number {\n  return match x {\n    A => 1,\n  }\n}\n",
        ];
        for src in sources {
            for d in diagnostics_of("main", src) {
                assert_eq!(
                    d.alternatives.is_some(),
                    d.alternatives_kind.is_some(),
                    "{}: alternatives {:?}, kind {:?}",
                    d.code,
                    d.alternatives,
                    d.alternatives_kind
                );
            }
        }
    }

    /// The first diagnostic with `code` that `src` produces, as
    /// `glyph check --json` would report it under `module_path`.
    /// Every typecheck diagnostic `src` produces, in the order the checker
    /// raised them.
    fn diagnostics_of(module_path: &str, src: &str) -> Vec<Diagnostic> {
        let module = glyph_parser::parse(src).expect("fixture parses");
        let symbols = glyph_resolver::collect_module_symbols(&module).expect("symbols collect");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _) = glyph_resolver::resolve_module(&module, symbols, &prelude);
        let (_types, errors) = glyph_typechecker::assign_types(&module, &resolved, &prelude);
        errors
            .iter()
            .map(|e| from_type_error(module_path, src, e, &module))
            .collect()
    }

    fn diagnostic_of(module_path: &str, src: &str, code: &str) -> Diagnostic {
        let module = glyph_parser::parse(src).expect("fixture parses");
        let symbols = glyph_resolver::collect_module_symbols(&module).expect("symbols collect");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _) = glyph_resolver::resolve_module(&module, symbols, &prelude);
        let (_types, errors) = glyph_typechecker::assign_types(&module, &resolved, &prelude);
        let err = errors
            .iter()
            .find(|e| e.code() == code)
            .unwrap_or_else(|| panic!("expected {code}: {errors:?}"));
        from_type_error(module_path, src, err, &module)
    }

    /// The first E0200 a source produces, as `glyph check --json` would report
    /// it under the module path `module_path`.
    fn e0200_of(module_path: &str, src: &str) -> Diagnostic {
        let module = glyph_parser::parse(src).expect("fixture parses");
        let symbols = glyph_resolver::collect_module_symbols(&module).expect("symbols collect");
        let prelude = glyph_resolver::build_prelude();
        let (resolved, _) = glyph_resolver::resolve_module(&module, symbols, &prelude);
        let (_types, errors) = glyph_typechecker::assign_types(&module, &resolved, &prelude);
        let err = errors
            .iter()
            .find(|e| e.code() == "E0200")
            .unwrap_or_else(|| panic!("expected E0200: {errors:?}"));
        from_type_error(module_path, src, err, &module)
    }

    /// The variants of `enum_name` in the source file at `path` (relative to
    /// this crate) whose message carries a suggestion: a field named for one
    /// (`suggestion`, `nearest`) or an `#[error]` that says "did you mean".
    ///
    /// Read from the source rather than from a list someone keeps, so a
    /// variant added with a suggestion field and no subject handling fails
    /// the test below. A tuple variant has no field names and is not caught;
    /// none of these enums uses one for a suggestion.
    fn suggestion_variants_in(path: &str, enum_name: &str) -> BTreeSet<String> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        let src = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let header = format!("pub enum {enum_name} {{");
        let start = src.find(&header).unwrap_or_else(|| panic!("no `{header}` in {}", path.display()));
        let body = &src[start + header.len()..];
        let body = &body[..body.find("\n}\n").expect("the enum's closing brace")];
        let mut found = BTreeSet::new();
        let mut current: Option<String> = None;
        let mut attrs = String::new();
        for line in body.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let indent = line.len() - trimmed.len();
            if indent == 4 && trimmed.starts_with(|c: char| c.is_ascii_uppercase()) {
                let name: String = trimmed.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                if attrs.contains("did you mean") {
                    found.insert(name.clone());
                }
                attrs.clear();
                current = Some(name);
                continue;
            }
            if indent == 4 {
                attrs.push_str(trimmed);
                continue;
            }
            let field = trimmed.split(':').next().unwrap_or_default();
            let names_a_suggestion = trimmed.contains(':')
                && field.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                && (field.contains("suggest") || field.contains("nearest"));
            if names_a_suggestion {
                if let Some(name) = &current {
                    found.insert(name.clone());
                }
            } else {
                attrs.push_str(trimmed);
            }
        }
        found
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Review 88, 4b: every error variant whose message carries a suggestion
    /// has its subject handled. The lists `resolve_subject` and
    /// `type_subject` clear are the lists the error enums' own source says
    /// carry one, and the stages whose conversion computes no subject (the
    /// lexer, the parser, the emitter) carry none.
    #[test]
    fn every_suggestion_bearing_variant_has_a_subject() {
        let cases: [(&str, &str, BTreeSet<String>); 5] = [
            ("../glyph-resolver/src/error.rs", "ResolveError", names(RESOLVE_SUGGESTION_VARIANTS)),
            ("../glyph-typechecker/src/lib.rs", "TypeError", names(TYPE_SUGGESTION_VARIANTS)),
            ("../glyph-emit/src/lib.rs", "EmitError", BTreeSet::new()),
            ("../glyph-parser/src/error.rs", "ParseError", BTreeSet::new()),
            ("../glyph-lexer/src/error.rs", "LexError", BTreeSet::new()),
        ];
        for (path, enum_name, handled) in cases {
            assert_eq!(
                suggestion_variants_in(path, enum_name),
                handled,
                "`{enum_name}`: a variant whose message carries a suggestion needs its subject \
                 computed in `diagnostic.rs` (review 88, 4b)"
            );
        }
    }

    /// Each listed variant, rendered with and without its suggestion. With
    /// one, the subject is the message the variant gives with none; without
    /// one, there is nothing to clear and the subject is the message. In both
    /// the message itself, what `glyph check` prints, is untouched.
    #[test]
    fn a_subject_is_the_message_without_its_suggestion() {
        let span = Span::new(0, 1);
        let resolve = |suggestion: &str| {
            [
                ResolveError::UnknownStdModule {
                    path: "std/sokcet".into(),
                    suggestion: suggestion.into(),
                    span,
                },
                ResolveError::UnknownExportedName {
                    name: "zzz".into(),
                    module: "orders".into(),
                    suggestion: suggestion.into(),
                    exports: vec!["create".into()],
                    span,
                },
            ]
        };
        let types = |suggestion: Option<&str>| {
            [
                TypeError::UnknownField {
                    field: "nmae".into(),
                    type_name: "User".into(),
                    second_name_for: None,
                    fields: vec!["name".into()],
                    record: None,
                    builtin: None,
                    tagged: None,
                    param: None,
                    suggestion: suggestion.map(str::to_string),
                    literal: None,
                    span,
                },
                TypeError::UnknownVariantPattern {
                    union: "Color".into(),
                    name: "Rde".into(),
                    suggestion: suggestion.map(str::to_string),
                    span,
                },
                TypeError::UnknownLiteralPattern {
                    union: "Mode".into(),
                    value: "manuel".into(),
                    suggestion: suggestion.map(str::to_string),
                    span,
                },
            ]
        };
        let src = "x";
        let module = glyph_parser::parse("module main\n").expect("parses");
        let mut seen = BTreeSet::new();
        for (with, without) in resolve(" (did you mean `x`?)").iter().zip(resolve("")) {
            let d = from_resolve_error("main", src, with, &module);
            assert_eq!(d.message, with.to_string());
            assert_eq!(d.subject(), without.to_string(), "{with:?}");
            assert_ne!(d.subject(), d.message);
            let bare = from_resolve_error("main", src, &without, &module);
            assert_eq!((bare.subject.as_deref(), bare.subject()), (None, bare.message.as_str()));
            seen.insert(format!("{with:?}").split([' ', '{']).next().unwrap_or_default().to_string());
        }
        assert_eq!(seen, names(RESOLVE_SUGGESTION_VARIANTS));
        let mut seen = BTreeSet::new();
        for (with, without) in types(Some("x")).iter().zip(types(None)) {
            let d = from_type_error("main", src, with, &module);
            assert_eq!(d.message, with.to_string());
            assert_eq!(d.subject(), without.to_string(), "{with:?}");
            assert_ne!(d.subject(), d.message);
            let bare = from_type_error("main", src, &without, &module);
            assert_eq!((bare.subject.as_deref(), bare.subject()), (None, bare.message.as_str()));
            seen.insert(format!("{with:?}").split([' ', '{']).next().unwrap_or_default().to_string());
        }
        assert_eq!(seen, names(TYPE_SUGGESTION_VARIANTS));
    }
}
