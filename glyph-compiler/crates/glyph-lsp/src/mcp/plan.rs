//! `glyph_plan`: every edit one change needs, in order, each with the query
//! that justifies it.
//!
//! A plan decides nothing. It runs the queries that already answer the change
//! (`glyph_variants`, `glyph_impact`, `glyph_implementations`, `glyph_calls`,
//! `glyph_references`, and `glyph_symbol` for where the declaration is), and
//! lists every site they return, once, with the consequence the query that
//! returned it states. A site two queries return is one entry, carrying the
//! query that states a consequence as its `source` and the other under
//! `also`. Nothing is listed that no query returned, and every site a query
//! returned is listed: `check_exact_or_absent.py` checks both directions
//! against the queries' own answers (`plan-sites`).
//!
//! The order is the order an edit goes in: the declaration, then the values
//! that implement it, then the sites that use it, each by file and line. For a
//! variant change the sites that absorb the change go first, because they
//! keep compiling and nothing else will point at them.

use super::*;

/// The changes a plan answers, in `glyph_impact`'s vocabulary where it has
/// the word.
pub(crate) const PLAN_CHANGES: &[&str] = &[
    "rename",
    "remove",
    "change_signature_type",
    "add_variant",
    "remove_variant",
    "add_member",
    "change_field_type",
];

/// The argument each change takes beside `entity`, if any.
fn extra_for(change: &str) -> Option<&'static str> {
    match change {
        "rename" => Some("new_name"),
        "add_variant" | "remove_variant" => Some("variant"),
        "add_member" | "change_field_type" => Some("field"),
        _ => None,
    }
}

const EXTRAS: &[&str] = &["new_name", "variant", "field"];

/// The plan's default and largest length before `budget` cuts it.
const DEFAULT_LIMIT: u64 = 200;

const ABSORBS_FLAG: &str = "compiles and stops being right";

/// What a plan holds, stated once in the manual and in full in the verbose
/// answer.
pub(crate) const PLAN_GUARANTEE: &str = "Every entry is a site one of `sources` returned for this change, under `source` and any of `also`, and every site those queries returned is an entry. The consequence is the one `source` states; an entry whose sources state none says so in `because`.";

/// What the compact answer leaves out, said in it.
const VERBOSE_ADDS: &str = "`verbose: true` adds each entry's range, enclosing declaration, reasons and other sources, the text of what each source could not count, and the guarantee.";

/// One query the plan ran, with the arguments it ran it with and its answer.
struct Source {
    query: &'static str,
    arguments: Value,
    answer: Value,
}

impl Source {
    fn label(&self) -> Value {
        json!({ "query": self.query, "arguments": self.arguments })
    }
}

/// The edit group an entry goes in, in plan order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Group {
    Declaration,
    Implementation,
    Caller,
}

impl Group {
    fn wire(self) -> &'static str {
        match self {
            Group::Declaration => "declaration",
            Group::Implementation => "implementation",
            Group::Caller => "caller",
        }
    }
}

/// One site as a source query returned it.
struct Candidate {
    source: usize,
    group: Group,
    path: String,
    range: Value,
    enclosing: Value,
    /// The consequence the source states, or `None` where it states none.
    consequence: Option<String>,
    because: Value,
    context: Value,
    edit: String,
    /// The source returned this as the declaration's own site, where the edit
    /// is made rather than a site the edit breaks.
    is_declaration: bool,
}

/// One entry of the plan: a site, and every source that returned it.
struct Entry {
    first: Candidate,
    also: Vec<usize>,
}

/// What the change is about, read from the arguments.
struct Ask {
    entity: String,
    module: String,
    name: String,
    field_form: Option<String>,
    change: String,
    extra: Option<String>,
    path: Option<Value>,
    limit: u64,
    /// The full answer rather than the compact one.
    verbose: bool,
}

fn read_ask(args: &Value) -> Result<Ask, String> {
    let (module, name, field_form) = read_entity(args)?;
    let change = match args.get("change") {
        Some(Value::String(c)) if PLAN_CHANGES.contains(&c.as_str()) => c.clone(),
        Some(Value::String(c)) => {
            return Err(format!(
                "`{c}` is not a change a plan answers. The changes are: {}.",
                PLAN_CHANGES.join(", ")
            ))
        }
        None | Some(Value::Null) => {
            return Err(format!(
                "`change` is required: the edit you are about to make, one of {}. A plan is \
                 the edit list for one change, and with none named there is nothing to list.",
                PLAN_CHANGES.join(", ")
            ))
        }
        Some(other) => return Err(format!("`change` must be a string, got `{other}`")),
    };
    let wanted = extra_for(&change);
    // An argument the change does not take is refused rather than ignored:
    // read and dropped, it would answer a question the caller did not ask.
    for key in EXTRAS {
        let given = !matches!(args.get(*key), None | Some(Value::Null));
        if given && wanted != Some(*key) {
            return Err(match wanted {
                Some(w) => format!("`{change}` takes `{w}`, not `{key}`."),
                None => format!("`{change}` takes no argument besides `entity`; `{key}` is not read by it."),
            });
        }
    }
    let extra = match wanted {
        None => None,
        Some(key) => match args.get(key) {
            Some(Value::String(v)) if is_identifier(v) => Some(v.clone()),
            Some(Value::String(v)) => {
                return Err(format!("`{key}` must be a Glyph identifier, got `{v}`."))
            }
            None | Some(Value::Null) => {
                return Err(format!("`{change}` needs `{key}` beside `entity`."))
            }
            Some(other) => return Err(format!("`{key}` must be a string, got `{other}`")),
        },
    };
    let field_ok = matches!(change.as_str(), "rename" | "remove");
    if field_form.is_some() && !field_ok {
        return Err(format!(
            "`{change}` is asked of a declaration, not of `module::Record.field`. Name the record \
             as `entity`{}.",
            match wanted {
                Some("field") => " and the field as `field`",
                _ => "",
            }
        ));
    }
    if change == "rename" {
        let current = field_form.as_deref().unwrap_or(&name);
        if extra.as_deref() == Some(current) {
            return Err(format!("`new_name` is `{current}` already, so it is no change."));
        }
    }
    let limit = match args.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => n,
            _ => return Err(format!("`limit` must be a positive integer, got `{v}`")),
        },
    };
    let path = match args.get("path") {
        None | Some(Value::Null) => None,
        Some(p) => Some(p.clone()),
    };
    let verbose = match args.get("verbose") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => return Err(format!("`verbose` must be a boolean, got `{other}`")),
    };
    let entity = match &field_form {
        Some(f) => format!("{module}::{name}.{f}"),
        None => format!("{module}::{name}"),
    };
    Ok(Ask { entity, module, name, field_form, change, extra, path, limit, verbose })
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Run one source query through the same `call_tool` an MCP client reaches.
fn run(server: &mut Server, query: &'static str, arguments: Value) -> Result<Source, String> {
    let text = call_tool(&json!({ "name": format!("glyph_{query}"), "arguments": arguments }), server)
        .map_err(|e| format!("`glyph_{query}` refused the question this plan rests on: {e}"))?;
    let answer: Value = serde_json::from_str(&text)
        .map_err(|e| format!("`glyph_{query}` answered something that is not JSON: {e}"))?;
    Ok(Source { query, arguments, answer })
}

/// `arguments` with `path` added when the caller named a project file.
fn with_path(mut arguments: Value, ask: &Ask) -> Value {
    if let Some(p) = &ask.path {
        arguments["path"] = p.clone();
    }
    arguments
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(|s| s.as_str()).unwrap_or_default().to_string()
}

fn null_or(v: &Value, key: &str) -> Value {
    v.get(key).cloned().unwrap_or(Value::Null)
}

/// `glyph_plan`.
pub(super) fn tool_plan(args: &Value, server: &mut Server) -> Result<String, String> {
    let ask = read_ask(args)?;
    let mut sources: Vec<Source> = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();

    // Where the declaration is, and the file a query that addresses a name
    // by file has to be asked in.
    let symbol = run(server, "symbol", with_path(json!({ "entity": format!("{}::{}", ask.module, ask.name) }), &ask))?;
    let decl_path = str_of(&symbol.answer, "path");
    if decl_path.is_empty() {
        return Err(format!(
            "`{}::{}` has no `.glyph` file in this project, so there is nothing here to edit.",
            ask.module, ask.name
        ));
    }

    match ask.change.as_str() {
        "rename" | "remove" => plan_rename_or_remove(&ask, &decl_path, server, &mut sources, &mut candidates)?,
        "change_signature_type" => plan_signature(&ask, server, &mut sources, &mut candidates)?,
        "add_variant" => plan_add_variant(&ask, &decl_path, symbol, server, &mut sources, &mut candidates)?,
        "remove_variant" => plan_remove_variant(&ask, &decl_path, server, &mut sources, &mut candidates)?,
        "add_member" => plan_add_member(&ask, symbol, server, &mut sources, &mut candidates)?,
        "change_field_type" => plan_field_type(&ask, &decl_path, server, &mut sources, &mut candidates)?,
        _ => unreachable!("read_ask admits only PLAN_CHANGES"),
    }

    let full = render(&ask, &sources, candidates);
    Ok(to_json(&match ask.verbose {
        true => full,
        false => compact(&full),
    }))
}

// ============================================================================
// Reading sites out of each source's answer
// ============================================================================

/// The sites of a `glyph_impact` answer: every entry, and the declaration's
/// own name each search names under `excluded`.
fn impact_candidates(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    for e in source.answer["impact"].as_array().into_iter().flatten() {
        let verdict = e.get("verdict").and_then(|v| v.as_str()).map(str::to_string);
        let relation = str_of(e, "relation");
        let edit = edit_for(ask, source.query, &relation, verdict.as_deref(), e);
        out.push(Candidate {
            source: idx,
            group: Group::Caller,
            path: str_of(e, "path"),
            range: null_or(e, "range"),
            enclosing: null_or(e, "entity"),
            consequence: verdict,
            because: null_or(e, "because"),
            context: null_or(e, "context"),
            edit,
            is_declaration: false,
        });
    }
    for search in source.answer["searches"].as_array().into_iter().flatten() {
        for x in search["excluded"].as_array().into_iter().flatten() {
            out.push(Candidate {
                source: idx,
                group: Group::Declaration,
                path: str_of(x, "path"),
                range: null_or(x, "range"),
                enclosing: null_or(x, "entity"),
                consequence: None,
                because: null_or(x, "why"),
                context: null_or(x, "context"),
                edit: declaration_edit(ask),
                is_declaration: true,
            });
        }
    }
}

/// The sites of a `glyph_variants` answer: `sites`, `nested` and `unkeyed`.
fn variants_candidates(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    for list in ["sites", "nested", "unkeyed"] {
        for s in source.answer[list].as_array().into_iter().flatten() {
            let consequence = s.get("consequence").and_then(|v| v.as_str()).map(str::to_string);
            let edit = edit_for(ask, source.query, "MATCH_SITES", consequence.as_deref(), s);
            out.push(Candidate {
                source: idx,
                group: Group::Caller,
                path: str_of(s, "path"),
                range: null_or(s, "range"),
                enclosing: null_or(s, "declaration"),
                because: match consequence {
                    Some(_) => Value::Null,
                    None => json!(format!("`glyph_variants` reports this site's state as `{}`", str_of(s, "state"))),
                },
                consequence,
                context: Value::Null,
                edit,
                is_declaration: false,
            });
        }
    }
}

/// The sites of a `glyph_references` answer: every `CALLS` and `REFERENCES`
/// edge for a symbol, or every `FIELD_ACCESS` site and unkeyed site for a
/// field.
fn references_candidates(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    if let Some(relations) = source.answer["relations"].as_object() {
        for (relation, r) in relations {
            if relation == "GENERATED_FROM" {
                continue;
            }
            for e in r["edges"].as_array().into_iter().flatten() {
                out.push(Candidate {
                    source: idx,
                    group: Group::Caller,
                    path: str_of(e, "path"),
                    range: null_or(e, "range"),
                    enclosing: null_or(e, "from"),
                    consequence: None,
                    because: Value::Null,
                    context: null_or(e, "context"),
                    edit: edit_for(ask, source.query, relation, None, e),
                    is_declaration: false,
                });
            }
        }
        return;
    }
    for list in ["sites", "unkeyed"] {
        for s in source.answer[list].as_array().into_iter().flatten() {
            let is_declaration = str_of(s, "access") == "declaration";
            out.push(Candidate {
                source: idx,
                group: if is_declaration { Group::Declaration } else { Group::Caller },
                path: str_of(s, "path"),
                range: null_or(s, "range"),
                enclosing: null_or(s, "declaration"),
                consequence: None,
                because: Value::Null,
                context: Value::Null,
                edit: match is_declaration {
                    true => declaration_edit(ask),
                    false => edit_for(ask, source.query, "FIELD_ACCESS", None, s),
                },
                is_declaration,
            });
        }
    }
}

/// The sites of a `glyph_calls` answer: every edge.
fn calls_candidates(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    for e in source.answer["edges"].as_array().into_iter().flatten() {
        out.push(Candidate {
            source: idx,
            group: Group::Caller,
            path: str_of(e, "path"),
            range: null_or(e, "range"),
            enclosing: null_or(e, "from"),
            consequence: None,
            because: Value::Null,
            context: null_or(e, "context"),
            edit: edit_for(ask, source.query, &str_of(e, "kind"), None, e),
            is_declaration: false,
        });
    }
}

/// The sites of a `glyph_implementations` answer: every implementation.
fn implementations_candidates(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    for i in source.answer["implementations"].as_array().into_iter().flatten() {
        out.push(Candidate {
            source: idx,
            group: Group::Implementation,
            path: str_of(i, "path"),
            range: null_or(i, "range"),
            enclosing: null_or(i, "enclosing"),
            consequence: None,
            because: Value::Null,
            context: Value::Null,
            edit: edit_for(ask, source.query, "", None, i),
            is_declaration: false,
        });
    }
}

/// The declaration's own site, as `glyph_symbol` reports it.
fn symbol_candidate(ask: &Ask, idx: usize, source: &Source, out: &mut Vec<Candidate>) {
    out.push(Candidate {
        source: idx,
        group: Group::Declaration,
        path: str_of(&source.answer, "path"),
        range: null_or(&source.answer, "range"),
        enclosing: null_or(&source.answer, "entity"),
        consequence: None,
        because: json!("this is the declaration, which is where the edit is made rather than a site the edit breaks"),
        context: Value::Null,
        edit: declaration_edit(ask),
        is_declaration: true,
    });
}

// ============================================================================
// The sources each change rests on
// ============================================================================

fn push(sources: &mut Vec<Source>, source: Source) -> usize {
    sources.push(source);
    sources.len() - 1
}

/// `rename` and `remove`: `glyph_references` for the sites, `glyph_impact`
/// for the consequence at each.
fn plan_rename_or_remove(
    ask: &Ask,
    decl_path: &str,
    server: &mut Server,
    sources: &mut Vec<Source>,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let impact = run(server, "impact", with_path(json!({ "entity": ask.entity, "change": { "kind": ask.change } }), ask))?;
    let name = match &ask.field_form {
        Some(f) => format!("{}.{f}", ask.name),
        None => ask.name.clone(),
    };
    let mut ref_args = json!({ "path": decl_path, "name": name });
    if ask.field_form.is_none() {
        ref_args["relation"] = json!(["CALLS", "REFERENCES"]);
    }
    let references = run(server, "references", ref_args)?;
    let i = push(sources, impact);
    impact_candidates(ask, i, &sources[i], out);
    let r = push(sources, references);
    references_candidates(ask, r, &sources[r], out);
    // A record literal writes the field as a key, and `FIELD_ACCESS` does not
    // hold literals: the literals the checker held to the record are
    // `glyph_implementations`' answer.
    if let Some(field) = &ask.field_form {
        let entity = format!("{}::{}", ask.module, ask.name);
        let implementations = run(server, "implementations", with_path(json!({ "entity": entity, "member": field }), ask))?;
        let m = push(sources, implementations);
        implementations_candidates(ask, m, &sources[m], out);
    }
    Ok(())
}

/// `change_signature_type`: `glyph_impact` for every use with its verdict,
/// and `glyph_calls` for every caller, through a decided binding or a field
/// included.
fn plan_signature(ask: &Ask, server: &mut Server, sources: &mut Vec<Source>, out: &mut Vec<Candidate>) -> Result<(), String> {
    let impact = run(server, "impact", with_path(json!({ "entity": ask.entity, "change": { "kind": "change_signature_type" } }), ask))?;
    let calls = run(server, "calls", with_path(json!({ "entity": ask.entity, "direction": "incoming", "depth": 1 }), ask))?;
    let i = push(sources, impact);
    impact_candidates(ask, i, &sources[i], out);
    let c = push(sources, calls);
    calls_candidates(ask, c, &sources[c], out);
    Ok(())
}

/// `add_variant`: `glyph_variants` with the proposed name for every match
/// site, `glyph_impact` for the same change, and `glyph_symbol` for the union.
fn plan_add_variant(
    ask: &Ask,
    decl_path: &str,
    symbol: Source,
    server: &mut Server,
    sources: &mut Vec<Source>,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let variant = ask.extra.clone().unwrap_or_default();
    let variants = run(server, "variants", json!({ "path": decl_path, "name": ask.name, "proposed_variant": variant }))?;
    let impact = run(server, "impact", with_path(json!({ "entity": ask.entity, "change": { "kind": "add_variant", "variant": variant } }), ask))?;
    let s = push(sources, symbol);
    symbol_candidate(ask, s, &sources[s], out);
    let v = push(sources, variants);
    variants_candidates(ask, v, &sources[v], out);
    let i = push(sources, impact);
    impact_candidates(ask, i, &sources[i], out);
    Ok(())
}

/// `remove_variant`: `glyph_impact` for every site that names the variant or
/// matches on the union, with its verdict, and `glyph_variants` for every
/// match site.
fn plan_remove_variant(
    ask: &Ask,
    decl_path: &str,
    server: &mut Server,
    sources: &mut Vec<Source>,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let variant = ask.extra.clone().unwrap_or_default();
    let impact = run(server, "impact", with_path(json!({ "entity": ask.entity, "change": { "kind": "remove_variant", "variant": variant } }), ask))?;
    let variants = run(server, "variants", json!({ "path": decl_path, "name": ask.name }))?;
    let i = push(sources, impact);
    impact_candidates(ask, i, &sources[i], out);
    let v = push(sources, variants);
    variants_candidates(ask, v, &sources[v], out);
    Ok(())
}

/// `add_member`: `glyph_implementations` for every value that implements the
/// record, and `glyph_symbol` for the record.
fn plan_add_member(
    ask: &Ask,
    symbol: Source,
    server: &mut Server,
    sources: &mut Vec<Source>,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let field = ask.extra.clone().unwrap_or_default();
    {
        let (_, project) = hierarchy::entity_project(&with_path(json!({}), ask), server)?;
        let view = hierarchy::project_view(project);
        let target = hierarchy::resolve_target(&view, &ask.module, &ask.name)?;
        match &target.kind {
            hierarchy::TargetKind::FnType => {
                return Err(format!(
                    "`{}` is a function type and has no members to add. `add_member` is asked of \
                     a record.",
                    ask.entity
                ))
            }
            hierarchy::TargetKind::Record { fields } if fields.contains(&field) => {
                return Err(format!(
                    "`{}` already declares a field `{field}`, so adding it is not the change it \
                     looks like.",
                    ask.entity
                ))
            }
            hierarchy::TargetKind::Record { .. } => {}
        }
    }
    let implementations = run(server, "implementations", with_path(json!({ "entity": ask.entity }), ask))?;
    // A second name (D46) is answered as the declaration it names, and that
    // declaration is where the field goes.
    let declaration = str_of(&implementations.answer, "declaration");
    let symbol = match declaration.is_empty() || declaration == ask.entity {
        true => symbol,
        false => run(server, "symbol", with_path(json!({ "entity": declaration }), ask))?,
    };
    let s = push(sources, symbol);
    symbol_candidate(ask, s, &sources[s], out);
    if let Some(c) = out.last_mut() {
        c.edit = format!("add the field `{field}` to `{}`", str_of(&sources[s].answer, "name"));
    }
    let m = push(sources, implementations);
    implementations_candidates(ask, m, &sources[m], out);
    Ok(())
}

/// `change_field_type`: `glyph_references` on the field for every read and
/// write, and `glyph_implementations` with the field as `member` for the value
/// each implementation supplies for it.
fn plan_field_type(
    ask: &Ask,
    decl_path: &str,
    server: &mut Server,
    sources: &mut Vec<Source>,
    out: &mut Vec<Candidate>,
) -> Result<(), String> {
    let field = ask.extra.clone().unwrap_or_default();
    let references = run(server, "references", json!({ "path": decl_path, "name": format!("{}.{field}", ask.name) }))?;
    let implementations = run(server, "implementations", with_path(json!({ "entity": ask.entity, "member": field }), ask))?;
    let r = push(sources, references);
    references_candidates(ask, r, &sources[r], out);
    let m = push(sources, implementations);
    implementations_candidates(ask, m, &sources[m], out);
    Ok(())
}

// ============================================================================
// The one-line instruction at each site
// ============================================================================

fn subject(ask: &Ask) -> String {
    match (&ask.field_form, ask.change.as_str()) {
        (Some(f), _) => f.clone(),
        (None, "add_member" | "change_field_type" | "add_variant" | "remove_variant") => {
            ask.extra.clone().unwrap_or_default()
        }
        (None, _) => ask.name.clone(),
    }
}

fn declaration_edit(ask: &Ask) -> String {
    let x = subject(ask);
    let new = ask.extra.clone().unwrap_or_default();
    match ask.change.as_str() {
        "rename" => format!("rename the declaration of `{x}` to `{new}`"),
        "remove" => format!("remove the declaration of `{x}`"),
        "change_signature_type" => format!("change the parameter's type in the declaration of `{x}`"),
        "add_variant" => format!("add the variant `{x}` to `{}`", ask.name),
        "remove_variant" => format!("remove the variant `{x}` from `{}`", ask.name),
        "add_member" => format!("add the field `{x}` to `{}`", ask.name),
        "change_field_type" => format!("change the type of `{x}` in `{}`", ask.name),
        _ => String::new(),
    }
}

/// The instruction for one site, read off the change, the query that
/// returned the site, the relation or edge kind it returned it under, and the
/// consequence it states.
fn edit_for(ask: &Ask, query: &str, relation: &str, consequence: Option<&str>, site: &Value) -> String {
    let x = subject(ask);
    if consequence == Some("SAFE") {
        return "no edit: the query proved this site still correct".to_string();
    }
    match (ask.change.as_str(), query) {
        ("rename", "implementations") => format!("rename the key `{x}` in this record literal to `{}`", ask.extra.clone().unwrap_or_default()),
        ("remove", "implementations") => format!("remove the key `{x}` from this record literal"),
        ("rename", _) => format!("rename this reference to `{}`", ask.extra.clone().unwrap_or_default()),
        ("remove", _) => format!("remove or replace this use of `{x}`"),
        ("add_variant", _) => match consequence {
            Some("WILL_FAIL") => format!("add an arm for `{x}`"),
            Some("ABSORBS") => format!("add an arm for `{x}`, or confirm the catch-all is right for it"),
            Some("NOT_INDEXED") => format!("read this match: it was never keyed to `{}`, so whether it needs an arm for `{x}` is not known", ask.name),
            _ => format!("read this match: nothing was concluded here about `{x}`"),
        },
        ("remove_variant", _) if relation == "MATCH_SITES" => match consequence {
            Some("WILL_FAIL") => format!("remove the arm for `{x}`"),
            None => format!("check this match for an arm naming `{x}`"),
            _ => format!("read this match: nothing was concluded here about `{x}`"),
        },
        ("remove_variant", _) if relation == "CALLS" => format!("replace this construction of `{x}`"),
        ("remove_variant", _) => format!("remove or replace this use of `{x}`"),
        ("change_signature_type", "calls") => match relation {
            "value" => format!(
                "check that this call, through the binding read at line {}, passes what the new signature takes",
                site["via"]["range"]["start"]["line"].as_u64().map_or(0, |l| l + 1)
            ),
            "through_field" => format!(
                "check this call through `{}` passes what the new signature takes",
                str_of(site, "field")
            ),
            _ => "pass an argument of the new type".to_string(),
        },
        ("change_signature_type", _) if relation == "CALLS" => "pass an argument of the new type".to_string(),
        ("change_signature_type", _) => format!("check that the slot this use of `{x}` fills takes the new signature"),
        ("add_member", _) => match site.get("spread").and_then(|s| s.as_bool()) {
            Some(true) => format!("supply `{x}` in this record literal, or in the value it spreads in"),
            _ => format!("supply `{x}` in this record literal"),
        },
        ("change_field_type", "implementations") => format!("supply a value of the new type for `{x}` in this record literal"),
        ("change_field_type", _) => match str_of(site, "access").as_str() {
            "write" => format!("write a value of the new type to `{x}` here"),
            _ => format!("check this use of `{x}` against the new type"),
        },
        _ => String::new(),
    }
}

// ============================================================================
// The answer
// ============================================================================

fn site_key(path: &str, range: &Value) -> (String, String) {
    (path.to_string(), range.to_string())
}

fn range_start(range: &Value) -> (u64, u64) {
    (
        range["start"]["line"].as_u64().unwrap_or(u64::MAX),
        range["start"]["character"].as_u64().unwrap_or(u64::MAX),
    )
}

fn render(ask: &Ask, sources: &[Source], candidates: Vec<Candidate>) -> Value {
    // One entry per site. A candidate stating a consequence goes first, so
    // the entry's `source` is the query its consequence comes from.
    let mut ordered = candidates;
    ordered.sort_by_key(|c| c.consequence.is_none() && !c.is_declaration);
    let mut entries: Vec<Entry> = Vec::new();
    let mut at: BTreeMap<(String, String), usize> = BTreeMap::new();
    for c in ordered {
        let key = site_key(&c.path, &c.range);
        match at.get(&key) {
            Some(&i) => {
                let e = &mut entries[i];
                if c.is_declaration && !e.first.is_declaration {
                    // A query named the site as the declaration's own: that
                    // is what it is, whichever query listed it first.
                    e.first.group = Group::Declaration;
                    e.first.is_declaration = true;
                    e.first.edit = c.edit.clone();
                    if e.first.consequence.is_none() {
                        e.first.because = c.because.clone();
                    }
                }
                if c.group == Group::Implementation && e.first.group == Group::Caller {
                    e.first.group = Group::Implementation;
                }
                if !e.also.contains(&c.source) && e.first.source != c.source {
                    e.also.push(c.source);
                }
            }
            None => {
                at.insert(key, entries.len());
                entries.push(Entry { first: c, also: Vec::new() });
            }
        }
    }
    let variant_change = matches!(ask.change.as_str(), "add_variant" | "remove_variant");
    entries.sort_by(|a, b| {
        let rank = |e: &Entry| -> (u8, Group) {
            let absorbs = variant_change && e.first.consequence.as_deref() == Some("ABSORBS");
            (u8::from(!absorbs), e.first.group)
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.first.path.cmp(&b.first.path))
            .then_with(|| range_start(&a.first.range).cmp(&range_start(&b.first.range)))
    });

    let mut consequences: BTreeMap<&str, usize> =
        ["WILL_FAIL", "ABSORBS", "SAFE", "UNDETERMINED", "NOT_INDEXED"].into_iter().map(|w| (w, 0)).collect();
    let mut files: BTreeMap<String, usize> = BTreeMap::new();
    let mut declarations = 0usize;
    let mut rendered: Vec<Value> = Vec::new();
    for e in &entries {
        let c = &e.first;
        *files.entry(c.path.clone()).or_default() += 1;
        let (consequence, because, absent) = match (&c.consequence, c.is_declaration) {
            (Some(word), _) => (json!(word), c.because.clone(), Value::Null),
            (None, true) => {
                declarations += 1;
                (Value::Null, Value::Null, c.because.clone())
            }
            (None, false) => (
                json!("UNDETERMINED"),
                json!(format!(
                    "`glyph_{}` lists this site and states no consequence for it, and no other \
                     query this plan ran returned it with one",
                    sources[c.source].query
                )),
                Value::Null,
            ),
        };
        if let Some(word) = consequence.as_str() {
            if let Some(n) = consequences.get_mut(word) {
                *n += 1;
            }
        }
        let mut v = json!({
            "group": c.group.wire(),
            "path": c.path,
            "range": c.range,
            "enclosing": c.enclosing,
            "edit": c.edit,
            "consequence": consequence,
            "because": because,
            "source": sources[c.source].label(),
            "also": e.also.iter().map(|&i| sources[i].label()).collect::<Vec<_>>(),
            "context": c.context,
        });
        if c.enclosing.is_null() {
            v["enclosing_absent"] = json!("the site is at module level, inside no declaration");
        }
        if !absent.is_null() {
            v["consequence_absent"] = absent;
        }
        if variant_change && consequence == "ABSORBS" {
            v["flag"] = json!(ABSORBS_FLAG);
        }
        rendered.push(v);
    }
    let total = rendered.len();
    let limit = usize::try_from(ask.limit).unwrap_or(usize::MAX);
    rendered.truncate(limit);
    let listed = rendered.len();

    let (not_counted, unindexed) = coverage(sources);
    let mut change = json!({ "kind": ask.change });
    if let (Some(key), Some(v)) = (extra_for(&ask.change), &ask.extra) {
        change[key] = json!(v);
    }
    let lines = summary_lines(total, declarations, &consequences, files.len());
    let mut listed_paths: Vec<String> = rendered.iter().map(|e| str_of(e, "path")).collect();
    listed_paths.sort();
    listed_paths.dedup();
    let mut answer = json!({
        "entity": ask.entity,
        "change": change,
        "sources": sources.iter().map(Source::label).collect::<Vec<_>>(),
        "plan": rendered,
        "summary": {
            "entries": total,
            "declaration": declarations,
            "consequences": consequences,
            "files": files,
            "lines": lines,
        },
        "not_counted": not_counted,
        "unindexed": unindexed,
        "budget": {
            "limit": limit,
            "total": total,
            "listed": listed,
            "cut": total - listed,
        },
        "guarantee": PLAN_GUARANTEE,
    });
    match verify_next(&listed_paths) {
        Some(next) => answer["next"] = next,
        None => answer["next_absent"] = json!("the plan lists no site, so there is no file to check"),
    }
    answer
}

/// The default answer: each entry's place, edit, consequence and source
/// query, and the counts. Everything else is the verbose answer's, which
/// `plan-sites` checks in full; this is a projection of it and drops no
/// entry.
fn compact(full: &Value) -> Value {
    let entries: Vec<Value> = full["plan"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let line = e["range"]["start"]["line"].as_u64().map_or(0, |l| l + 1);
            let mut v = json!({
                "at": format!("{}:{line}", str_of(e, "path")),
                "group": e["group"],
                "edit": e["edit"],
                "consequence": e["consequence"],
                "source": e["source"]["query"],
            });
            if !e["context"].is_null() {
                v["context"] = e["context"].clone();
            }
            v
        })
        .collect();
    let consequences: serde_json::Map<String, Value> = full["summary"]["consequences"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, n)| n.as_u64().unwrap_or(0) > 0)
        .map(|(k, n)| (k.clone(), n.clone()))
        .collect();
    let mut out = json!({
        "entity": full["entity"],
        "change": full["change"],
        "sources": full["sources"],
        "plan": entries,
        "summary": {
            "entries": full["summary"]["entries"],
            "declaration": full["summary"]["declaration"],
            "consequences": consequences,
            "files": full["summary"]["files"].as_object().map_or(0, serde_json::Map::len),
            "cut": full["budget"]["cut"],
        },
        "not_counted": full["not_counted"].as_array().map_or(0, Vec::len),
        "unindexed": full["unindexed"],
        "verbose": VERBOSE_ADDS,
        "guarantee": guarantee_pointer("glyph_plan"),
        "next": full["next"],
    });
    if let Some(why) = full.get("next_absent") {
        out["next_absent"] = why.clone();
    }
    out
}

fn summary_lines(total: usize, declarations: usize, consequences: &BTreeMap<&str, usize>, files: usize) -> Vec<String> {
    let mut lines = vec![format!(
        "{total} {} across {files} {}",
        if total == 1 { "edit" } else { "edits" },
        if files == 1 { "file" } else { "files" }
    )];
    if declarations > 0 {
        lines.push(format!("{declarations} at the declaration"));
    }
    for (word, n) in consequences {
        if *n > 0 {
            lines.push(format!("{n} {word}"));
        }
    }
    lines
}

/// The union of what each source says it could not count, each item tagged
/// with the query that said it, and the files any source could not read.
fn coverage(sources: &[Source]) -> (Vec<Value>, Vec<String>) {
    let mut not_counted: Vec<Value> = Vec::new();
    let mut unindexed: BTreeSet<String> = BTreeSet::new();
    let mut add = |item: Value| {
        if !not_counted.contains(&item) {
            not_counted.push(item);
        }
    };
    let paths = |list: &Value, unindexed: &mut BTreeSet<String>| {
        for p in list.as_array().into_iter().flatten() {
            match p.as_str() {
                Some(s) => unindexed.insert(s.to_string()),
                None => unindexed.insert(str_of(p, "path")),
            };
        }
    };
    for s in sources {
        let q = s.query;
        let a = &s.answer;
        match q {
            "impact" => {
                for search in a["searches"].as_array().into_iter().flatten() {
                    for why in search["not_indexed"].as_array().into_iter().flatten() {
                        add(json!({ "source": q, "search": search["id"], "why": why }));
                    }
                    paths(&search["unindexed"], &mut unindexed);
                }
            }
            "variants" => {
                for item in a["summary"]["not_counted"].as_array().into_iter().flatten() {
                    add(tagged(q, item));
                }
                paths(&a["unindexed"], &mut unindexed);
            }
            "references" => {
                if let Some(relations) = a["relations"].as_object() {
                    for (relation, r) in relations {
                        for why in r["not_indexed"].as_array().into_iter().flatten() {
                            add(json!({ "source": q, "relation": relation, "why": why }));
                        }
                        paths(&r["unindexed"], &mut unindexed);
                    }
                } else {
                    for why in a["not_indexed"].as_array().into_iter().flatten() {
                        add(json!({ "source": q, "relation": a["relation"], "why": why }));
                    }
                    paths(&a["unindexed"], &mut unindexed);
                }
            }
            "calls" | "implementations" => {
                for item in a["not_counted"].as_array().into_iter().flatten() {
                    add(tagged(q, item));
                }
                paths(&a["unindexed"], &mut unindexed);
            }
            _ => {}
        }
    }
    unindexed.remove("");
    (not_counted, unindexed.into_iter().collect())
}

fn tagged(query: &str, item: &Value) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("source".to_string(), json!(query));
    match item.as_object() {
        Some(map) => {
            for (k, v) in map {
                out.insert(k.clone(), v.clone());
            }
        }
        None => {
            out.insert("why".to_string(), item.clone());
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The fixture `check_exact_or_absent.py` reads as `plan-sites`.
    const STATUS: &str = include_str!("../../../../../tests/exact-or-absent/plan-sites/src/status.glyph");
    const VIEW: &str = include_str!("../../../../../tests/exact-or-absent/plan-sites/src/view.glyph");
    const FMT: &str = include_str!("../../../../../tests/exact-or-absent/plan-sites/src/fmt.glyph");
    const MAIN: &str = include_str!("../../../../../tests/exact-or-absent/plan-sites/src/main.glyph");
    /// And the one it reads as `implementation-sites`, for `add_member`.
    const PAY: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/pay.glyph");
    const SHOP: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/shop.glyph");

    fn project(files: &[(&str, &str)]) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "glyph_plan_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("package.json"), "{ \"name\": \"fx\", \"private\": true, \"glyph\": { \"src\": \"src\" } }\n").unwrap();
        for (name, text) in files {
            std::fs::write(dir.join("src").join(name), text).unwrap();
        }
        dir
    }

    fn plan_sites() -> PathBuf {
        project(&[("status.glyph", STATUS), ("view.glyph", VIEW), ("fmt.glyph", FMT), ("main.glyph", MAIN)])
    }

    fn implementation_sites() -> PathBuf {
        project(&[("pay.glyph", PAY), ("shop.glyph", SHOP)])
    }

    fn ask(server: &mut Server, tool: &str, args: Value) -> Value {
        let text = call_tool(&json!({ "name": tool, "arguments": args }), server)
            .unwrap_or_else(|e| panic!("{tool} refused: {e}"));
        serde_json::from_str(&text).unwrap()
    }

    fn refused(server: &mut Server, args: Value) -> String {
        call_tool(&json!({ "name": "glyph_plan", "arguments": args }), server).expect_err("expected a refusal")
    }

    type Site = (String, String);

    fn key(v: &Value) -> Site {
        (v["path"].as_str().unwrap_or_default().to_string(), v["range"].to_string())
    }

    /// The sites one source's answer returns, read here on their own rather
    /// than through the plan's code, so the two readings are compared.
    fn source_sites(query: &str, a: &Value) -> BTreeSet<Site> {
        let mut out = BTreeSet::new();
        let mut each = |list: &Value| {
            for s in list.as_array().into_iter().flatten() {
                out.insert(key(s));
            }
        };
        match query {
            "impact" => {
                each(&a["impact"]);
                for search in a["searches"].as_array().into_iter().flatten() {
                    each(&search["excluded"]);
                }
            }
            "variants" => {
                each(&a["sites"]);
                each(&a["nested"]);
                each(&a["unkeyed"]);
            }
            "references" => match a["relations"].as_object() {
                Some(relations) => {
                    for (name, r) in relations {
                        if name != "GENERATED_FROM" {
                            each(&r["edges"]);
                        }
                    }
                }
                None => {
                    each(&a["sites"]);
                    each(&a["unkeyed"]);
                }
            },
            "calls" => each(&a["edges"]),
            "implementations" => each(&a["implementations"]),
            "symbol" => {
                out.insert(key(a));
            }
            other => panic!("a plan cited `{other}`, which is not a source"),
        }
        out
    }

    /// The agreement: the plan's sites are the union of its sources' sites,
    /// and every entry is a site of its `source` and of each of `also`.
    fn agrees(server: &mut Server, mut args: Value) -> Value {
        args["verbose"] = json!(true);
        let plan = ask(server, "glyph_plan", args.clone());
        let mut union: BTreeSet<Site> = BTreeSet::new();
        let mut by_label: BTreeMap<String, BTreeSet<Site>> = BTreeMap::new();
        for s in plan["sources"].as_array().unwrap() {
            let query = s["query"].as_str().unwrap();
            let answer = ask(server, &format!("glyph_{query}"), s["arguments"].clone());
            let sites = source_sites(query, &answer);
            union.extend(sites.iter().cloned());
            by_label.insert(s.to_string(), sites);
        }
        let entries = plan["plan"].as_array().unwrap();
        let listed: BTreeSet<Site> = entries.iter().map(key).collect();
        assert_eq!(listed.len(), entries.len(), "a site is listed twice: {plan}");
        assert_eq!(listed, union, "{args}: the plan's sites are not its sources' sites: {plan}");
        for e in entries {
            for label in std::iter::once(&e["source"]).chain(e["also"].as_array().unwrap()) {
                let sites = &by_label[&label.to_string()];
                assert!(sites.contains(&key(e)), "{e} is not a site of {label}");
            }
        }
        plan
    }

    fn line(e: &Value) -> u64 {
        e["range"]["start"]["line"].as_u64().unwrap() + 1
    }

    #[test]
    fn add_variant_lists_the_absorbing_match_first_and_every_match() {
        let root = plan_sites();
        let mut server = Server::new(root);
        let plan = agrees(&mut server, json!({ "entity": "status::Status", "change": "add_variant", "variant": "Refunded" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["consequence"], "ABSORBS", "{plan}");
        assert_eq!(entries[0]["flag"], ABSORBS_FLAG, "{plan}");
        assert_eq!(entries[0]["enclosing"], "status::is_open", "{plan}");
        assert_eq!(entries[1]["group"], "declaration", "{plan}");
        let will_fail: Vec<&Value> = entries.iter().filter(|e| e["consequence"] == "WILL_FAIL").collect();
        assert_eq!(will_fail.len(), 3, "{plan}");
        assert!(will_fail.iter().all(|e| e["edit"] == "add an arm for `Refunded`"), "{plan}");
        // The match inside the `@example` is no site of either source, and is
        // named under `not_counted` by the one that names the class.
        assert!(
            plan["not_counted"].as_array().unwrap().iter().any(|n| n["why"].as_str().unwrap_or_default().contains("@example")),
            "{plan}"
        );
    }

    #[test]
    fn remove_variant_lists_each_arm_and_each_use() {
        let mut server = Server::new(plan_sites());
        let plan = agrees(&mut server, json!({ "entity": "status::Status", "change": "remove_variant", "variant": "Paused" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["group"], "declaration", "{plan}");
        assert_eq!(plan["summary"]["consequences"]["SAFE"], 1, "{plan}");
        assert!(entries.iter().any(|e| e["context"] == "example"), "{plan}");
    }

    #[test]
    fn add_member_lists_the_five_implementations() {
        let mut server = Server::new(implementation_sites());
        let plan = agrees(&mut server, json!({ "entity": "pay::PaymentProcessor", "change": "add_member", "field": "refund" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["group"], "declaration", "{plan}");
        let implementations: Vec<&Value> = entries.iter().filter(|e| e["group"] == "implementation").collect();
        assert_eq!(implementations.len(), 5, "{plan}");
        // One of them spreads another value in.
        let spread = "supply `refund` in this record literal, or in the value it spreads in";
        assert_eq!(implementations.iter().filter(|e| e["edit"] == spread).count(), 1, "{plan}");
        assert!(implementations.iter().all(|e| e["edit"] == "supply `refund` in this record literal" || e["edit"] == spread), "{plan}");
        // The literal nothing held to the type is the source's own
        // `not_counted`, carried over with its site.
        let structural = plan["not_counted"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["class"] == "structural")
            .expect("structural is carried over");
        assert_eq!(structural["sites"].as_array().map(Vec::len), Some(1), "{plan}");
        // Through a second name, the field goes in the record it names.
        let through = agrees(&mut server, json!({ "entity": "pay::Processor", "change": "add_member", "field": "refund" }));
        assert_eq!(through["plan"][0]["enclosing"], "pay::PaymentProcessor", "{through}");
        assert!(refused(&mut server, json!({ "entity": "pay::PaymentProcessor", "change": "add_member", "field": "cancel" })).contains("already declares"));
        assert!(refused(&mut server, json!({ "entity": "pay::Handler", "change": "add_member", "field": "x" })).contains("function type"));
    }

    #[test]
    fn change_signature_type_lists_direct_value_and_field_callers() {
        let mut server = Server::new(plan_sites());
        let plan = agrees(&mut server, json!({ "entity": "fmt::wrap", "change": "change_signature_type" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["group"], "declaration", "{plan}");
        let from_calls: BTreeSet<&str> = entries
            .iter()
            .filter(|e| e["source"]["query"] == "calls")
            .map(|e| e["enclosing"].as_str().unwrap())
            .collect();
        // The call through the binding and the call through the field are
        // `glyph_calls` sites alone; the direct calls are both sources'.
        assert_eq!(from_calls, BTreeSet::from(["fmt::show", "fmt::wrapped"]), "{plan}");
        assert!(entries.iter().any(|e| e["source"]["query"] == "impact"
            && e["also"].as_array().unwrap().iter().any(|a| a["query"] == "calls")), "{plan}");
    }

    #[test]
    fn rename_lists_a_reference_in_a_doc_fence() {
        let mut server = Server::new(plan_sites());
        let plan = agrees(&mut server, json!({ "entity": "fmt::wrap", "change": "rename", "new_name": "bracket" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["group"], "declaration", "{plan}");
        assert_eq!(entries[0]["edit"], "rename the declaration of `wrap` to `bracket`", "{plan}");
        let fence = entries.iter().find(|e| e["context"] == "doc_run").expect("the doc fence's reference");
        assert_eq!(fence["edit"], "rename this reference to `bracket`", "{plan}");
        // A field is renamed too, its record literals included.
        let field = agrees(&mut server, json!({ "entity": "fmt::Formatter.render", "change": "rename", "new_name": "draw" }));
        assert!(field["plan"].as_array().unwrap().iter().any(|e| e["group"] == "implementation"), "{field}");
    }

    #[test]
    fn remove_marks_every_reference_will_fail() {
        let mut server = Server::new(plan_sites());
        let plan = agrees(&mut server, json!({ "entity": "main::unused_helper", "change": "remove" }));
        let entries = plan["plan"].as_array().unwrap();
        assert_eq!(entries[0]["group"], "declaration", "{plan}");
        assert!(entries[0]["consequence"].is_null() && entries[0]["consequence_absent"].is_string(), "{plan}");
        assert_eq!(entries.len(), 3, "{plan}");
        assert!(entries[1..].iter().all(|e| e["consequence"] == "WILL_FAIL"), "{plan}");
    }

    #[test]
    fn change_field_type_lists_reads_and_literals() {
        let mut server = Server::new(plan_sites());
        let plan = agrees(&mut server, json!({ "entity": "fmt::Formatter", "change": "change_field_type", "field": "render" }));
        let groups: Vec<&str> = plan["plan"].as_array().unwrap().iter().map(|e| e["group"].as_str().unwrap()).collect();
        assert_eq!(groups, ["declaration", "implementation", "caller"], "{plan}");
    }

    /// Declaration, then implementations, then callers, each by file and line.
    #[test]
    fn the_order_is_declaration_implementations_callers() {
        let mut server = Server::new(implementation_sites());
        let plan = ask(&mut server, "glyph_plan", json!({ "entity": "pay::cancel_card", "change": "change_signature_type", "verbose": true }));
        let entries = plan["plan"].as_array().unwrap();
        let keys: Vec<(Group, String, u64)> = entries
            .iter()
            .map(|e| {
                let g = match e["group"].as_str().unwrap() {
                    "declaration" => Group::Declaration,
                    "implementation" => Group::Implementation,
                    _ => Group::Caller,
                };
                (g, e["path"].as_str().unwrap().to_string(), line(e))
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted, "{plan}");
    }

    /// A plan longer than `limit` is cut after ordering, and says so.
    #[test]
    fn a_long_plan_is_cut_with_its_counts() {
        let mut server = Server::new(plan_sites());
        let plan = ask(&mut server, "glyph_plan", json!({ "entity": "fmt::wrap", "change": "rename", "new_name": "b", "limit": 3, "verbose": true }));
        assert_eq!(plan["plan"].as_array().map(Vec::len), Some(3), "{plan}");
        assert_eq!(plan["budget"]["listed"], 3, "{plan}");
        let total = plan["budget"]["total"].as_u64().unwrap();
        assert_eq!(plan["budget"]["cut"].as_u64().unwrap(), total - 3, "{plan}");
        assert_eq!(plan["summary"]["entries"].as_u64().unwrap(), total, "{plan}");
    }

    /// The default answer is the verbose one projected: the same entries in
    /// the same order, at the same places, with the same edits, consequences
    /// and source queries, and the counts. The text it leaves out is named in
    /// `verbose`, and the guarantee is a pointer to the manual.
    #[test]
    fn the_default_plan_is_the_verbose_plan_projected() {
        let mut server = Server::new(plan_sites());
        for args in [
            json!({ "entity": "status::Status", "change": "add_variant", "variant": "Refunded" }),
            json!({ "entity": "fmt::wrap", "change": "rename", "new_name": "bracket" }),
            json!({ "entity": "fmt::wrap", "change": "rename", "new_name": "b", "limit": 3 }),
        ] {
            let small = ask(&mut server, "glyph_plan", args.clone());
            let mut wide = args.clone();
            wide["verbose"] = json!(true);
            let full = ask(&mut server, "glyph_plan", wide);
            let entries = full["plan"].as_array().unwrap();
            let listed = small["plan"].as_array().unwrap();
            assert_eq!(listed.len(), entries.len(), "{small}");
            for (s, f) in listed.iter().zip(entries) {
                assert_eq!(s["at"], format!("{}:{}", f["path"].as_str().unwrap(), line(f)), "{s}");
                for key in ["group", "edit", "consequence", "context"] {
                    assert_eq!(s[key], f[key], "{key}: {s} vs {f}");
                }
                assert_eq!(s["source"], f["source"]["query"], "{s}");
                assert!(s.get("because").is_none() && s.get("also").is_none() && s.get("range").is_none(), "{s}");
            }
            assert_eq!(small["sources"], full["sources"]);
            assert_eq!(small["summary"]["entries"], full["summary"]["entries"]);
            assert_eq!(small["summary"]["cut"], full["budget"]["cut"]);
            assert_eq!(small["not_counted"], json!(full["not_counted"].as_array().unwrap().len()));
            assert_eq!(full["guarantee"], PLAN_GUARANTEE);
            assert!(small["guarantee"].as_str().unwrap().contains("glyph llms --json"), "{small}");
            assert!(small["verbose"].as_str().unwrap().contains("verbose: true"), "{small}");
            assert_eq!(small["next"], full["next"]);
        }
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap", "change": "remove", "verbose": "yes" })).contains("`verbose` must be a boolean"));
    }

    /// A plan ends with the `glyph_verify` call for every file it lists, and
    /// that call runs as written.
    #[test]
    fn a_plan_ends_with_the_verify_call_for_its_files() {
        let mut server = Server::new(plan_sites());
        let plan = ask(&mut server, "glyph_plan", json!({ "entity": "status::Status", "change": "add_variant", "variant": "Refunded", "verbose": true }));
        let mut files: Vec<String> = plan["plan"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_string()).collect();
        files.sort();
        files.dedup();
        let next = &plan["next"];
        assert_eq!(next["tool"], "glyph_verify", "{plan}");
        assert_eq!(next["arguments"], json!({ "paths": files }), "{plan}");
        assert_eq!(next["command"], format!("glyph query verify {}", files.iter().map(|f| format!("--path {f}")).collect::<Vec<_>>().join(" ")));
        let verify = ask(&mut server, "glyph_verify", next["arguments"].clone());
        assert_eq!(verify["summary"]["clean"], true, "{verify}");
    }

    #[test]
    fn an_argument_the_change_does_not_take_is_refused() {
        let mut server = Server::new(plan_sites());
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap", "change": "remove", "variant": "X" })).contains("takes no argument"));
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap", "change": "rename" })).contains("needs `new_name`"));
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap", "change": "rename", "new_name": "wrap" })).contains("no change"));
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap", "change": "change_behavior" })).contains("not a change a plan answers"));
        assert!(refused(&mut server, json!({ "entity": "fmt::wrap" })).contains("`change` is required"));
    }
}
