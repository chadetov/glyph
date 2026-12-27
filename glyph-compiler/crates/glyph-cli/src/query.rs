//! `glyph query <tool> ...` — one CLI verb per MCP tool.
//!
//! The MCP server answers eighteen questions about a project, and until this verb
//! existed reaching any of them meant speaking JSON-RPC over a pipe. An agent
//! without an MCP client had grep and the diagnostics, which is the surface
//! Glyph exists to improve on.
//!
//! Every verb routes through [`glyph_lsp::call_mcp_tool`], which is the same
//! `call_tool` an MCP client reaches. Nothing here decides anything about a
//! program: it reads flags, builds the tool's argument object, prints the JSON
//! the tool returned, and turns a refusal into an exit code. A flag the caller
//! did not pass is left out of the object rather than defaulted, so a tool's
//! own refusal for a missing argument is what the caller sees, in the words
//! the tool states it in.

use std::path::PathBuf;

use clap::Subcommand;
use serde_json::{json, Map, Value};

/// Exit code for a tool refusal: the request was read and not answered. `1` is
/// reserved for a program the compiler rejected, which is a different thing,
/// and is what `glyph query verify` exits with when a file it checked has an
/// error.
const REFUSED: i32 = 2;
const REJECTED: i32 = 1;

#[derive(Subcommand)]
pub enum QueryCommand {
    /// Everything the compiler holds about one symbol: kind, identity,
    /// visibility, fields, variants with payloads and construction syntax,
    /// parameters and return, interface members, and whether a `match` over it
    /// must be exhaustive.
    Symbol {
        /// The symbol's `module::name` identity, or `module::Record.field`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: Option<String>,
        /// A `.glyph` file: with `--line`/`--character` it addresses a symbol
        /// by position, and with `--entity` it names which project to count
        /// that identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// 0-based line.
        #[arg(long)]
        line: Option<u32>,
        /// 0-based character (UTF-16 code units).
        #[arg(long)]
        character: Option<u32>,
    },
    /// Every diagnostic the compiler reports for one file, checked inside its
    /// project.
    Diagnostics {
        #[arg(long, value_name = "PATH")]
        path: String,
    },
    /// The type at a position.
    Hover {
        #[arg(long, value_name = "PATH")]
        path: String,
        #[arg(long)]
        line: u32,
        #[arg(long)]
        character: u32,
    },
    /// Where the name at a position is defined, following imports.
    Definition {
        #[arg(long, value_name = "PATH")]
        path: String,
        #[arg(long)]
        line: u32,
        #[arg(long)]
        character: u32,
    },
    /// Every edge into a symbol across the project, split by relation.
    References {
        #[arg(long, value_name = "PATH")]
        path: String,
        /// A top-level declaration, a variant, an import binding, or
        /// `Record.field`. Without it, address the symbol by position.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        line: Option<u32>,
        #[arg(long)]
        character: Option<u32>,
        /// Narrow the answer to one relation.
        #[arg(long, value_name = "RELATION")]
        relation: Option<String>,
    },
    /// Every `match` site in the project over one tagged union, and which
    /// variants each site's arms name.
    Variants {
        #[arg(long, value_name = "PATH")]
        path: String,
        /// The union's name as the file at `--path` spells it.
        #[arg(long)]
        name: String,
        #[arg(long, value_name = "RELATION")]
        relation: Option<String>,
        /// Ask the change form: what adding this variant does to each site.
        #[arg(long, value_name = "VARIANT")]
        proposed_variant: Option<String>,
    },
    /// What breaks if you make one named change to one declaration.
    Impact {
        /// The declaration's `module::name`, or `module::Record.field`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// The change kind: `add_variant`, `remove_variant`, `rename`,
        /// `change_arity`, `change_signature_type`, `remove`,
        /// `change_behavior`.
        #[arg(long, value_name = "KIND")]
        change: String,
        /// The variant `add_variant` and `remove_variant` are about.
        #[arg(long, value_name = "NAME")]
        variant: Option<String>,
        /// Under `change_arity`, the number of parameters after the edit,
        /// which decides each function value's slot.
        #[arg(long, value_name = "N")]
        arity: Option<u64>,
        /// Narrow to some of the change's carrier relations. Repeatable.
        #[arg(long, value_name = "RELATION")]
        relation: Vec<String>,
        /// Hops to answer. Defaults to 1, and under `change_behavior` to
        /// every caller the change reaches.
        #[arg(long)]
        depth: Option<u32>,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// Search the project's declarations by name substring.
    Symbols {
        /// Case-insensitive substring; empty matches everything.
        #[arg(long, default_value = "")]
        query: String,
    },
    /// Find the functions whose signature fits a function type: the project's
    /// `fn`s and function-typed `const`s and the stdlib's typed exports, in
    /// the tiers EXACT, ASSIGNABLE and UNDETERMINED.
    Signatures {
        /// A Glyph function type, written as an annotation would be:
        /// `fn(string) -> string`.
        #[arg(long = "type", value_name = "FN_TYPE")]
        type_: String,
        /// The file whose scope the type is written in. Needed for a type the
        /// project declares; with it each match says whether it is
        /// importable from there.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// The most matches to list. Defaults to 50.
        #[arg(long)]
        limit: Option<u64>,
    },
    /// What one declaration depends on: every declaration its own source
    /// names, split by relation.
    Dependencies {
        /// The declaration's `module::name`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// Narrow the answer to one relation.
        #[arg(long, value_name = "RELATION")]
        relation: Option<String>,
        /// Hops to answer. Defaults to 1.
        #[arg(long)]
        depth: Option<u32>,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// What one module makes visible to an importer.
    Exports {
        /// The module path as an `import` spells it.
        #[arg(long, value_name = "MODULE")]
        module: String,
        /// A file naming which project the module belongs to.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// The check after every edit: the files you changed and every module
    /// that imports them, with Glyph's own checker (no `tsc`, no `@example`
    /// tests). Exits 1 when a file it checked has an error.
    Verify {
        /// A `.glyph` file you changed. Repeatable; all in one project.
        #[arg(long = "path", value_name = "PATH", required = true)]
        paths: Vec<String>,
    },
    /// What implements a record-of-functions or function type: every value
    /// the checker held to it, and with `--member` what each supplies for
    /// that field.
    Implementations {
        /// The type's `module::name`, or `module::Record.field`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// A field of the record.
        #[arg(long, value_name = "FIELD")]
        member: Option<String>,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// The call hierarchy of one function: who calls it, or what it calls,
    /// 1 to 3 levels deep.
    Calls {
        /// The function's `module::name`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// `incoming` or `outgoing`.
        #[arg(long, value_name = "DIRECTION")]
        direction: String,
        /// Levels to answer, 1 to 3. Defaults to 1.
        #[arg(long)]
        depth: Option<u32>,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// Every module of the project in one call, one line each: its path, the
    /// project modules it imports, and its exports' names grouped by kind.
    Map {
        /// A file naming which project to map, needed only when the current
        /// directory holds more than one.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// One line per export with its kind, name and signature, instead of
        /// one line of names per module. Needs `--under`.
        #[arg(long)]
        signatures: bool,
        /// Map only the modules under this path prefix (`ledger`,
        /// `api/handlers`).
        #[arg(long, value_name = "PREFIX")]
        under: Option<String>,
    },
    /// Every edit one change needs, in order: the declaration, then the
    /// implementations, then the callers, each with the query behind it.
    /// The patch one rename, new variant, new member or added or removed
    /// parameter needs, with `verify` run on the patched tree in memory.
    /// Writes nothing: `glyph refactor` applies it.
    Refactor {
        /// `rename`, `add_variant`, `add_member` or `change_signature`.
        #[arg(long, value_name = "KIND")]
        kind: String,
        /// The declaration's `module::name`, or `module::Record.field`.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// The new name, for `rename`.
        #[arg(long, value_name = "NAME")]
        new_name: Option<String>,
        /// The variant, for `add_variant`.
        #[arg(long, value_name = "NAME")]
        variant: Option<String>,
        /// The variant's payload type, for `add_variant`.
        #[arg(long, value_name = "TYPE")]
        payload: Option<String>,
        /// The new field, for `add_member`.
        #[arg(long, value_name = "NAME")]
        field: Option<String>,
        /// The new field's type, for `add_member`.
        #[arg(long = "type", value_name = "TYPE")]
        ty: Option<String>,
        /// Declare the new field `f?: T`, for `add_member`.
        #[arg(long)]
        optional: bool,
        /// The parameter to add, as `name:type`, for `change_signature`.
        #[arg(long, value_name = "NAME:TYPE")]
        add_param: Option<String>,
        /// The position the added parameter takes, counted from 1.
        #[arg(long, value_name = "INDEX")]
        at: Option<u64>,
        /// The position of the parameter to remove, counted from 1, for
        /// `change_signature`.
        #[arg(long, value_name = "INDEX")]
        remove_param: Option<u64>,
        /// Delete a removed argument that is not a literal, a name or a field
        /// read, dropping what it does.
        #[arg(long)]
        drop_effects: bool,
        /// Refused: changing a parameter's type is not a mechanical edit.
        #[arg(long, value_name = "INDEX:TYPE")]
        param_type: Option<String>,
        /// Refused: changing the return type is not a mechanical edit.
        #[arg(long, value_name = "TYPE")]
        return_type: Option<String>,
        /// Refused: reordering the parameters is not a mechanical edit.
        #[arg(long, value_name = "ORDER")]
        reorder: Option<String>,
        /// Write a rename that changes what stored or sent data parses as.
        #[arg(long)]
        allow_wire_change: bool,
        /// Leave the matches whose catch-all takes the new variant as they are.
        #[arg(long)]
        leave_absorbing: bool,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    Plan {
        /// The declaration's `module::name`, or `module::Record.field` for
        /// `rename` and `remove` of a field.
        #[arg(long, value_name = "MODULE::NAME")]
        entity: String,
        /// The change: `rename`, `remove`, `change_signature_type`,
        /// `add_variant`, `remove_variant`, `add_member`,
        /// `change_field_type`.
        #[arg(long, value_name = "KIND")]
        change: String,
        /// The new name, for `rename`.
        #[arg(long, value_name = "NAME")]
        new_name: Option<String>,
        /// The variant, for `add_variant` and `remove_variant`.
        #[arg(long, value_name = "NAME")]
        variant: Option<String>,
        /// The field, for `add_member` and `change_field_type`.
        #[arg(long, value_name = "NAME")]
        field: Option<String>,
        /// The most entries to list. Defaults to 200.
        #[arg(long)]
        limit: Option<u64>,
        /// A file naming which project to count the identity in.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// Can a value of one type go where another is declared, asked of the
    /// checker's own comparison.
    Assignable {
        /// A `.glyph` file: the scope both types are read in.
        #[arg(long, value_name = "PATH")]
        path: String,
        /// The value's type: `module::name`, or a Glyph type expression.
        #[arg(long, value_name = "TYPE")]
        from: String,
        /// The declared type the value would go into.
        #[arg(long, value_name = "TYPE")]
        to: String,
    },
}

/// Insert `key` only when the caller passed it, so a tool's own refusal for a
/// missing argument is what reaches the caller.
fn put<T: Into<Value>>(out: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(v) = value {
        out.insert(key.to_string(), v.into());
    }
}

impl QueryCommand {
    /// The MCP tool this verb asks.
    pub fn tool(&self) -> &'static str {
        match self {
            QueryCommand::Symbol { .. } => "glyph_symbol",
            QueryCommand::Diagnostics { .. } => "glyph_diagnostics",
            QueryCommand::Hover { .. } => "glyph_hover",
            QueryCommand::Definition { .. } => "glyph_definition",
            QueryCommand::References { .. } => "glyph_references",
            QueryCommand::Variants { .. } => "glyph_variants",
            QueryCommand::Impact { .. } => "glyph_impact",
            QueryCommand::Symbols { .. } => "glyph_symbols",
            QueryCommand::Signatures { .. } => "glyph_signatures",
            QueryCommand::Assignable { .. } => "glyph_assignable",
            QueryCommand::Dependencies { .. } => "glyph_dependencies",
            QueryCommand::Exports { .. } => "glyph_exports",
            QueryCommand::Map { .. } => "glyph_map",
            QueryCommand::Verify { .. } => "glyph_verify",
            QueryCommand::Implementations { .. } => "glyph_implementations",
            QueryCommand::Calls { .. } => "glyph_calls",
            QueryCommand::Plan { .. } => "glyph_plan",
            QueryCommand::Refactor { .. } => "glyph_refactor",
        }
    }

    /// The tool's `arguments` object, exactly as an MCP client would send it.
    pub fn arguments(&self) -> Value {
        let mut out = Map::new();
        match self {
            QueryCommand::Symbol {
                entity,
                path,
                line,
                character,
            } => {
                put(&mut out, "entity", entity.clone());
                put(&mut out, "path", path.clone());
                put(&mut out, "line", *line);
                put(&mut out, "character", *character);
            }
            QueryCommand::Diagnostics { path } => {
                out.insert("path".to_string(), json!(path));
            }
            QueryCommand::Hover {
                path,
                line,
                character,
            }
            | QueryCommand::Definition {
                path,
                line,
                character,
            } => {
                out.insert("path".to_string(), json!(path));
                out.insert("line".to_string(), json!(line));
                out.insert("character".to_string(), json!(character));
            }
            QueryCommand::References {
                path,
                name,
                line,
                character,
                relation,
            } => {
                out.insert("path".to_string(), json!(path));
                put(&mut out, "name", name.clone());
                put(&mut out, "line", *line);
                put(&mut out, "character", *character);
                put(&mut out, "relation", relation.clone());
            }
            QueryCommand::Variants {
                path,
                name,
                relation,
                proposed_variant,
            } => {
                out.insert("path".to_string(), json!(path));
                out.insert("name".to_string(), json!(name));
                put(&mut out, "relation", relation.clone());
                put(&mut out, "proposed_variant", proposed_variant.clone());
            }
            QueryCommand::Impact {
                entity,
                change,
                variant,
                arity,
                relation,
                depth,
                path,
            } => {
                out.insert("entity".to_string(), json!(entity));
                let mut kind = Map::new();
                kind.insert("kind".to_string(), json!(change));
                put(&mut kind, "variant", variant.clone());
                put(&mut kind, "arity", *arity);
                out.insert("change".to_string(), Value::Object(kind));
                if !relation.is_empty() {
                    out.insert("relations".to_string(), json!(relation));
                }
                put(&mut out, "depth", *depth);
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Symbols { query } => {
                out.insert("query".to_string(), json!(query));
            }
            QueryCommand::Signatures { type_, path, limit } => {
                out.insert("type".to_string(), json!(type_));
                put(&mut out, "path", path.clone());
                put(&mut out, "limit", *limit);
            }
            QueryCommand::Assignable { path, from, to } => {
                out.insert("path".to_string(), json!(path));
                out.insert("from".to_string(), json!(from));
                out.insert("to".to_string(), json!(to));
            }
            QueryCommand::Dependencies {
                entity,
                relation,
                depth,
                path,
            } => {
                out.insert("entity".to_string(), json!(entity));
                put(&mut out, "relation", relation.clone());
                put(&mut out, "depth", *depth);
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Exports { module, path } => {
                out.insert("module".to_string(), json!(module));
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Map { path, signatures, under } => {
                put(&mut out, "path", path.clone());
                // A flag the caller did not pass is left out, as every other
                // verb leaves out an unpassed flag.
                put(&mut out, "signatures", signatures.then_some(true));
                put(&mut out, "under", under.clone());
            }
            QueryCommand::Verify { paths } => {
                out.insert("paths".to_string(), json!(paths));
            }
            QueryCommand::Implementations { entity, member, path } => {
                out.insert("entity".to_string(), json!(entity));
                put(&mut out, "member", member.clone());
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Calls {
                entity,
                direction,
                depth,
                path,
            } => {
                out.insert("entity".to_string(), json!(entity));
                out.insert("direction".to_string(), json!(direction));
                put(&mut out, "depth", *depth);
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Plan {
                entity,
                change,
                new_name,
                variant,
                field,
                limit,
                path,
            } => {
                out.insert("entity".to_string(), json!(entity));
                out.insert("change".to_string(), json!(change));
                put(&mut out, "new_name", new_name.clone());
                put(&mut out, "variant", variant.clone());
                put(&mut out, "field", field.clone());
                put(&mut out, "limit", *limit);
                put(&mut out, "path", path.clone());
            }
            QueryCommand::Refactor {
                kind,
                entity,
                new_name,
                variant,
                payload,
                field,
                ty,
                optional,
                add_param,
                at,
                remove_param,
                drop_effects,
                param_type,
                return_type,
                reorder,
                allow_wire_change,
                leave_absorbing,
                path,
            } => {
                return refactor_arguments(&RefactorArgs {
                    kind: kind.clone(),
                    entity: entity.clone(),
                    new_name: new_name.clone(),
                    variant: variant.clone(),
                    payload: payload.clone(),
                    field: field.clone(),
                    ty: ty.clone(),
                    optional: *optional,
                    add_param: add_param.clone(),
                    at: *at,
                    remove_param: *remove_param,
                    drop_effects: *drop_effects,
                    param_type: param_type.clone(),
                    return_type: return_type.clone(),
                    reorder: reorder.clone(),
                    allow_wire_change: *allow_wire_change,
                    leave_absorbing: *leave_absorbing,
                    path: path.clone(),
                })
            }
        }
        Value::Object(out)
    }
}

/// What `glyph refactor` and `glyph query refactor` ask.
pub struct RefactorArgs {
    pub kind: String,
    pub entity: String,
    pub new_name: Option<String>,
    pub variant: Option<String>,
    pub payload: Option<String>,
    pub field: Option<String>,
    pub ty: Option<String>,
    pub optional: bool,
    pub add_param: Option<String>,
    pub at: Option<u64>,
    pub remove_param: Option<u64>,
    pub drop_effects: bool,
    pub param_type: Option<String>,
    pub return_type: Option<String>,
    pub reorder: Option<String>,
    pub allow_wire_change: bool,
    pub leave_absorbing: bool,
    pub path: Option<String>,
}

/// `glyph_refactor`'s arguments: a flag not passed is left out.
pub fn refactor_arguments(a: &RefactorArgs) -> Value {
    let mut out = Map::new();
    out.insert("kind".to_string(), json!(a.kind));
    out.insert("entity".to_string(), json!(a.entity));
    put(&mut out, "new_name", a.new_name.clone());
    put(&mut out, "variant", a.variant.clone());
    put(&mut out, "payload", a.payload.clone());
    put(&mut out, "field", a.field.clone());
    put(&mut out, "type", a.ty.clone());
    put(&mut out, "optional", a.optional.then_some(true));
    put(&mut out, "add_param", a.add_param.clone());
    put(&mut out, "at", a.at);
    put(&mut out, "remove_param", a.remove_param);
    put(&mut out, "drop_effects", a.drop_effects.then_some(true));
    put(&mut out, "param_type", a.param_type.clone());
    put(&mut out, "return_type", a.return_type.clone());
    put(&mut out, "reorder", a.reorder.clone());
    put(&mut out, "allow_wire_change", a.allow_wire_change.then_some(true));
    put(&mut out, "leave_absorbing", a.leave_absorbing.then_some(true));
    put(&mut out, "path", a.path.clone());
    Value::Object(out)
}

/// Run one query. The tool's JSON goes to stdout and the exit code is 0; a
/// refusal goes to stderr with its reason and the exit code is 2. `verify` is
/// the one check among the verbs, and exits 1 when its answer is not clean.
pub fn run(root: Option<PathBuf>, command: &QueryCommand) -> i32 {
    let root = root
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    match glyph_lsp::call_mcp_tool(root, command.tool(), command.arguments()) {
        Ok(json) => {
            println!("{json}");
            let rejected = matches!(command, QueryCommand::Verify { .. })
                && serde_json::from_str::<Value>(&json)
                    .ok()
                    .and_then(|v| v["summary"]["clean"].as_bool())
                    != Some(true);
            if rejected {
                REJECTED
            } else {
                0
            }
        }
        Err(why) => {
            eprintln!("glyph query {}: {why}", command.tool());
            REFUSED
        }
    }
}

