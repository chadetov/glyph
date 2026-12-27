//! `glyph_refactor`: the edits one change needs, written as a patch.
//!
//! A refactor decides nothing about which sites change. It asks `glyph_plan`
//! for the same change and writes one edit per plan entry, at the entry's own
//! `(path, range)`. The only edits it adds are import lines a written arm
//! needs, each with `plan_entry` null and the reason. `check_exact_or_absent.py`
//! holds both directions (`refactor-plan`).
//!
//! It never writes a file. The answer carries the edits, a unified diff per
//! file, what it refused and why, and `verify`: `glyph_verify` run on the
//! patched tree held in memory, so the caller sees what the tree will report
//! before anything is written. `glyph refactor` applies the patch.
//!
//! Four kinds: `rename` (a function, a type, a variant, a record field or a
//! `const`); `add_variant`, which writes `V => todo("...")` (D105) into
//! every `match` that has to name the new variant; `add_member`, which adds a
//! field to a record and writes `f: todo("...")` into every literal that has
//! to supply it (`member.rs`); and `change_signature`, which adds or removes
//! one parameter and writes each call site to match (`signature.rs`).

use super::*;

/// What a `glyph_refactor` answer holds, stated once in the manual.
pub(crate) const REFACTOR_GUARANTEE: &str = "Every edit with a `plan_entry` fulfils the entry of `glyph_plan` at `plan_entry.path` and `plan_entry.range`, and every plan entry has one. The edit is made inside that range, or, for `change_signature`, across the parameter list or call the entry names. An edit with `plan_entry` null is an import line a written arm needs. `verify` is `glyph_verify` on the patched tree held in memory; nothing was written.";
use glyph_ast::Expr;

mod list;
mod member;
mod signature;

/// The kinds of change a refactor writes.
pub(crate) const REFACTOR_KINDS: &[&str] = &["rename", "add_variant", "add_member", "change_signature"];

/// Every argument a kind may take beside `kind`, `entity` and `path`.
const KIND_KEYS: &[&str] = &[
    "new_name",
    "variant",
    "payload",
    "leave_absorbing",
    "allow_wire_change",
    "field",
    "type",
    "optional",
    "add_param",
    "at",
    "remove_param",
    "drop_effects",
];

/// The signature changes `change_signature` refuses: each needs a decision at
/// every call site rather than a rewrite.
const NOT_MECHANICAL_KEYS: &[&str] = &["param_type", "return_type", "reorder"];

/// The start of the refusal for a signature change that is not mechanical.
const NOT_MECHANICAL: &str = "not a mechanical edit";

/// The refusal for an entity that names a module.
const MODULE_RENAME: &str = "renaming a module renames its file, which `glyph_refactor` does not do; it renames a declaration, addressed as `module::name`.";

/// The largest plan a refactor asks for. A plan this long is not cut: the
/// refactor refuses rather than write part of one.
const PLAN_LIMIT: u64 = 100_000;

/// What the caller asked for.
struct Ask {
    kind: &'static str,
    entity: String,
    module: String,
    name: String,
    field: Option<String>,
    /// `new_name` for a rename, the variant for `add_variant`, the field for
    /// `add_member`, the added parameter's name for `change_signature`.
    target: String,
    payload: Option<String>,
    /// The type of the added field or parameter.
    ty: Option<String>,
    optional: bool,
    /// `change_signature`: where the parameter goes, counted from 1.
    at: Option<usize>,
    /// `change_signature`: the parameter to remove, counted from 1.
    remove_param: Option<usize>,
    drop_effects: bool,
    allow_wire_change: bool,
    leave_absorbing: bool,
    path: Option<Value>,
}

impl Ask {
    /// The name the edit takes away or adds next to.
    fn old(&self) -> &str {
        self.field.as_deref().unwrap_or(&self.name)
    }
}

fn read_ask(args: &Value) -> Result<Ask, String> {
    let kind = match args.get("kind") {
        Some(Value::String(k)) => REFACTOR_KINDS
            .iter()
            .copied()
            .find(|x| x == k)
            .ok_or_else(|| format!("`{k}` is not a kind `glyph_refactor` writes. The kinds are: {}.", REFACTOR_KINDS.join(", ")))?,
        None | Some(Value::Null) => {
            return Err(format!("`kind` is required: one of {}.", REFACTOR_KINDS.join(", ")))
        }
        Some(other) => return Err(format!("`kind` must be a string, got `{other}`")),
    };
    let entity = match args.get("entity") {
        Some(Value::String(e)) => e.clone(),
        _ => return Err("`entity` is required: the declaration's `module::name`.".to_string()),
    };
    if !entity.contains("::") {
        return Err(MODULE_RENAME.to_string());
    }
    let (module, name, field) = read_entity(args)?;
    let string_arg = |key: &str| -> Result<Option<String>, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(other) => Err(format!("`{key}` must be a string, got `{other}`")),
        }
    };
    let flag = |key: &str| -> Result<bool, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(other) => Err(format!("`{key}` must be true or false, got `{other}`")),
        }
    };
    let given = |key: &str| !matches!(args.get(key), None | Some(Value::Null));
    let index = |key: &str| -> Result<Option<usize>, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => match v.as_u64() {
                Some(n) if n >= 1 => Ok(Some(n as usize)),
                _ => Err(format!("`{key}` is a parameter's position counted from 1, got `{v}`")),
            },
        }
    };
    if kind == "change_signature" {
        if let Some(key) = NOT_MECHANICAL_KEYS.iter().find(|k| given(k)) {
            return Err(format!(
                "{NOT_MECHANICAL}: `{key}` changes what every call site has to pass or do with the \
                 result, which is a decision at each site rather than a rewrite. Use `glyph_plan` with \
                 `change_signature_type` for the sites, and edit them yourself."
            ));
        }
    }
    let takes: &[&str] = match kind {
        "rename" => &["new_name", "allow_wire_change"],
        "add_variant" => &["variant", "payload", "leave_absorbing"],
        "add_member" => &["field", "type", "optional", "allow_wire_change"],
        _ => &["add_param", "at", "remove_param", "drop_effects"],
    };
    for key in KIND_KEYS.iter().chain(NOT_MECHANICAL_KEYS) {
        if given(key) && !takes.contains(key) {
            return Err(format!("`{kind}` does not take `{key}`."));
        }
    }
    if field.is_some() && kind != "rename" {
        let of = match kind {
            "add_variant" => "a union",
            "add_member" => "a record, with the new field as `field`",
            _ => "a function",
        };
        return Err(format!(
            "`{kind}` is asked of {of}, not of `module::Record.field`. Name the declaration as `entity`."
        ));
    }
    let needs = |key: &str| -> Result<String, String> {
        string_arg(key)?.ok_or_else(|| format!("`{kind}` needs `{key}` beside `entity`."))
    };
    let (target, ty) = match kind {
        "rename" => (needs("new_name")?, None),
        "add_variant" => (needs("variant")?, None),
        "add_member" => (needs("field")?, Some(needs("type")?)),
        _ => match (string_arg("add_param")?, given("remove_param")) {
            (Some(_), true) | (None, false) => {
                return Err(
                    "`change_signature` takes one of `add_param` (with `at`) or `remove_param`.".to_string()
                )
            }
            (Some(p), false) => {
                let (n, t) = p
                    .split_once(':')
                    .map(|(n, t)| (n.trim().to_string(), t.trim().to_string()))
                    .filter(|(n, t)| !n.is_empty() && !t.is_empty())
                    .ok_or_else(|| format!("`add_param` is `name:type`, got `{p}`"))?;
                if !given("at") {
                    return Err("`add_param` needs `at`, the position the parameter takes, counted from 1.".to_string());
                }
                if given("drop_effects") {
                    return Err("`drop_effects` goes with `remove_param`.".to_string());
                }
                (n, Some(t))
            }
            (None, true) => {
                if given("at") {
                    return Err("`at` goes with `add_param`.".to_string());
                }
                (String::new(), None)
            }
        },
    };
    Ok(Ask {
        kind,
        entity,
        module,
        name,
        field,
        target,
        payload: string_arg("payload")?,
        ty,
        optional: flag("optional")?,
        at: index("at")?,
        remove_param: index("remove_param")?,
        drop_effects: flag("drop_effects")?,
        allow_wire_change: flag("allow_wire_change")?,
        leave_absorbing: flag("leave_absorbing")?,
        path: args.get("path").filter(|p| !p.is_null()).cloned(),
    })
}

/// Run one tool through the same `call_tool` an MCP client reaches.
fn run(server: &mut Server, tool: &str, arguments: Value) -> Result<Value, String> {
    let text = call_tool(&json!({ "name": tool, "arguments": arguments }), server)?;
    serde_json::from_str(&text).map_err(|e| format!("`{tool}` answered something that is not JSON: {e}"))
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// FNV-1a over the file's bytes: the content hash `glyph refactor` compares
/// before it writes, so a file changed since the patch was computed is not
/// overwritten.
pub fn content_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

// ============================================================================
// The files the patch touches
// ============================================================================

/// One primitive replacement in a file's text, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Prim {
    start: usize,
    end: usize,
    new: String,
}

/// One file as read before the patch, and the replacements made in it.
struct FileEdit {
    text: String,
    index: LineIndex,
    prims: Vec<Prim>,
}

struct Files {
    root: PathBuf,
    /// The project root and the declaration's file, which name the project
    /// database every reading here asks.
    place: (PathBuf, PathBuf),
    by_path: BTreeMap<String, FileEdit>,
}

impl Files {
    fn new(root: PathBuf, place: (PathBuf, PathBuf)) -> Self {
        Files { root, place, by_path: BTreeMap::new() }
    }

    fn open(&mut self, path: &str) -> Result<&mut FileEdit, String> {
        if !self.by_path.contains_key(path) {
            let text = std::fs::read_to_string(self.root.join(path))
                .map_err(|e| format!("cannot read {path}: {e}"))?;
            let index = LineIndex::new(&text);
            self.by_path.insert(path.to_string(), FileEdit { text, index, prims: Vec::new() });
        }
        Ok(self.by_path.get_mut(path).expect("inserted above"))
    }

    /// The byte range of an LSP range in `path`.
    fn offsets(&mut self, path: &str, range: &Value) -> Result<(usize, usize), String> {
        let f = self.open(path)?;
        let at = |p: &Value| -> Option<usize> {
            let line = u32::try_from(p.get("line")?.as_u64()?).ok()?;
            let character = u32::try_from(p.get("character")?.as_u64()?).ok()?;
            Some(f.index.offset(&f.text, line, character))
        };
        match (at(&range["start"]), at(&range["end"])) {
            (Some(s), Some(e)) if s <= e => Ok((s, e)),
            _ => Err(format!("a plan entry in {path} carries no readable range: {range}")),
        }
    }

    fn add(&mut self, path: &str, prim: Prim) -> Result<(), String> {
        let f = self.open(path)?;
        if f.prims.contains(&prim) {
            return Ok(());
        }
        if let Some(other) = f.prims.iter().find(|p| overlaps(p, &prim)) {
            return Err(format!(
                "two edits in {path} overlap at bytes {}..{} and {}..{}, so the patch cannot be written",
                other.start, other.end, prim.start, prim.end
            ));
        }
        f.prims.push(prim);
        Ok(())
    }
}

fn overlaps(a: &Prim, b: &Prim) -> bool {
    if a.start == a.end || b.start == b.end {
        // Two insertions at one point would interleave in an order no one
        // chose; an insertion inside a replacement would be lost.
        return a.start == b.start || (a.start < b.start && b.start < a.end) || (b.start < a.start && a.start < b.end);
    }
    a.start < b.end && b.start < a.end
}

/// `text[start..end]` with every primitive inside it applied.
fn apply(text: &str, start: usize, end: usize, prims: &[Prim]) -> String {
    let mut inside: Vec<&Prim> = prims
        .iter()
        .filter(|p| start <= p.start && p.end <= end)
        .collect();
    inside.sort_by_key(|p| (p.start, p.end));
    let mut out = String::new();
    let mut at = start;
    for p in inside {
        out.push_str(&text[at..p.start]);
        out.push_str(&p.new);
        at = p.end;
    }
    out.push_str(&text[at..end]);
    out
}

// ============================================================================
// Unified diff
// ============================================================================

const CONTEXT: usize = 3;

/// A unified diff of one file, from its primitives.
fn unified_diff(path: &str, f: &FileEdit) -> String {
    let lines: Vec<&str> = f.text.split('\n').collect();
    let line_of = |offset: usize| -> usize { f.index.position(&f.text, offset).0 as usize };
    // Each primitive changes whole lines `l0..=l1` of the old text.
    let mut prims = f.prims.clone();
    prims.sort_by_key(|p| (p.start, p.end));
    let mut blocks: Vec<(usize, usize, Vec<Prim>)> = Vec::new();
    for p in prims {
        let (l0, l1) = (line_of(p.start), line_of(p.end));
        match blocks.last_mut() {
            Some(b) if l0 <= b.1 + 1 => {
                b.1 = b.1.max(l1);
                b.2.push(p);
            }
            _ => blocks.push((l0, l1, vec![p])),
        }
    }
    let line_start = |l: usize| -> usize { lines[..l].iter().map(|x| x.len() + 1).sum() };
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let mut delta: isize = 0;
    let mut i = 0;
    while i < blocks.len() {
        // A hunk holds every block within twice the context of the last.
        let mut j = i;
        while j + 1 < blocks.len() && blocks[j + 1].0 <= blocks[j].1 + 2 * CONTEXT + 1 {
            j += 1;
        }
        let first = blocks[i].0.saturating_sub(CONTEXT);
        let real = if f.text.ends_with('\n') { lines.len() - 1 } else { lines.len() };
        let last = (blocks[j].1 + CONTEXT).min(real.saturating_sub(1));
        let mut body = String::new();
        let (mut old_n, mut new_n) = (0usize, 0usize);
        let mut l = first;
        let mut hunk_delta: isize = 0;
        for b in &blocks[i..=j] {
            while l < b.0 {
                body.push_str(&format!(" {}\n", lines[l]));
                old_n += 1;
                new_n += 1;
                l += 1;
            }
            let s = line_start(b.0);
            let e = line_start(b.1) + lines[b.1].len();
            let replaced = apply(&f.text, s, e, &b.2);
            for x in &lines[b.0..=b.1] {
                body.push_str(&format!("-{x}\n"));
                old_n += 1;
            }
            let new_lines: Vec<&str> = replaced.split('\n').collect();
            for x in &new_lines {
                body.push_str(&format!("+{x}\n"));
                new_n += 1;
            }
            hunk_delta += new_lines.len() as isize - (b.1 - b.0 + 1) as isize;
            l = b.1 + 1;
        }
        while l <= last {
            body.push_str(&format!(" {}\n", lines[l]));
            old_n += 1;
            new_n += 1;
            l += 1;
        }
        let new_first = (first as isize + delta) as usize;
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", first + 1, old_n, new_first + 1, new_n));
        out.push_str(&body);
        delta += hunk_delta;
        i = j + 1;
    }
    out
}

// ============================================================================
// The tool
// ============================================================================

/// A refusal: why, and the sites it is about.
struct Refusal {
    reason: String,
    sites: Vec<Value>,
}

fn site(path: &str, range: &Value) -> Value {
    json!({ "path": path, "range": range })
}

/// `glyph_refactor`.
pub(super) fn tool_refactor(args: &Value, server: &mut Server) -> Result<String, String> {
    Ok(to_json(&refactor(args, server)?))
}

fn refactor(args: &Value, server: &mut Server) -> Result<Value, String> {
    let ask = match read_ask(args) {
        Ok(ask) => ask,
        Err(why) if why == MODULE_RENAME => {
            return Ok(json!({
                "kind": args["kind"],
                "entity": args["entity"],
                "edits": [],
                "patch": [],
                "files": [],
                "refused": [{ "reason": format!("module: `{}` names a module, and {MODULE_RENAME}", str_of(args, "entity")), "sites": [] }],
                "summary": { "applies": false, "edits": 0, "plan_entries": Value::Null, "files": 0, "lines": ["refused before any edit: a module is not renamed"] },
                "verify": Value::Null,
                "verify_absent": "the change was refused before a patch existed",
            }))
        }
        Err(why) if why.starts_with(NOT_MECHANICAL) => {
            return Ok(json!({
                "kind": args["kind"],
                "entity": args["entity"],
                "edits": [],
                "patch": [],
                "files": [],
                "refused": [{ "reason": why, "sites": [] }],
                "summary": { "applies": false, "edits": 0, "plan_entries": Value::Null, "files": 0, "lines": ["refused before any edit: not a mechanical edit"] },
                "verify": Value::Null,
                "verify_absent": "the change was refused before a patch existed",
            }))
        }
        Err(why) => return Err(why),
    };
    let root = server.root.clone();
    let mut refused: Vec<Refusal> = Vec::new();

    // What the entity is, and whether Glyph owns it.
    let decl_entity = format!("{}::{}", ask.module, ask.name);
    let mut symbol_args = json!({ "entity": decl_entity });
    if let Some(p) = &ask.path {
        symbol_args["path"] = p.clone();
    }
    let symbol = run(server, "glyph_symbol", symbol_args)?;
    let kind = str_of(&symbol, "kind");
    let owned = !str_of(&symbol, "path").is_empty() && str_of(&symbol, "origin") == "glyph";
    if !owned {
        let why = match (str_of(&symbol, "path").is_empty(), str_of(&symbol, "origin").as_str()) {
            (true, _) => format!("`{decl_entity}` is declared by no `.glyph` file of this project (a stdlib or prelude name)"),
            (false, "extern") => format!("`{decl_entity}` is an `extern_ts` declaration, whose definition is TypeScript no Glyph pass reads"),
            (false, o) => format!("`{decl_entity}` is not declared in Glyph source (origin `{o}`)"),
        };
        refused.push(Refusal {
            reason: format!("not owned: {why}, so its uses outside this project cannot be rewritten."),
            sites: vec![],
        });
        return Ok(refused_answer(&ask, refused, None));
    }

    // Which name rule the new name follows, and what the kind is asked of.
    let what = match (ask.kind, &ask.field, kind.as_str()) {
        ("rename", Some(_), "record") => Subject::Field,
        ("rename", Some(f), "union") => {
            let is_variant = symbol["variants"].as_array().into_iter().flatten().any(|v| v["name"] == f.as_str());
            return Err(match is_variant {
                true => format!(
                    "`{}` writes the variant `{f}` as if it were a field of `{}`: a variant is addressed as \
                     `{}::{f}`.",
                    ask.entity, ask.name, ask.module
                ),
                false => format!(
                    "`{}` names a field of the union `{decl_entity}`, which has none: a union has variants, \
                     each addressed as `{}::Variant`, and a field is renamed on a record.",
                    ask.entity, ask.module
                ),
            });
        }
        ("rename", Some(_), other) => {
            return Err(format!("`{}` names a field of a {other}; a field is renamed on a record.", ask.entity))
        }
        ("rename", None, "function") => Subject::Function,
        ("rename", None, "const") => Subject::Const,
        ("rename", None, "variant") => Subject::Variant,
        ("rename", None, "record" | "union" | "alias" | "literal_union" | "interface") => Subject::Type,
        ("rename", None, other) => {
            return Err(format!(
                "`{decl_entity}` is a {other}. `rename` covers a function, a type, a variant, a record \
                 field and a `const`."
            ))
        }
        ("add_variant", _, "union") => Subject::Union,
        ("add_variant", _, other) => {
            return Err(format!(
                "`{decl_entity}` is a {other}, not a tagged union, so it has no variants to add to."
            ))
        }
        ("add_member", _, "record" | "alias") => Subject::Member,
        ("add_member", _, other) => {
            refused.push(Refusal {
                reason: format!("not a record: `{decl_entity}` is a {other}, and `add_member` adds a field to a record."),
                sites: vec![],
            });
            return Ok(refused_answer(&ask, refused, None));
        }
        ("change_signature", _, "function") => Subject::Signature,
        ("change_signature", _, other) => {
            refused.push(Refusal {
                reason: format!(
                    "not a function: `{decl_entity}` is a {other}, and `change_signature` changes a function \
                     declaration's parameters."
                ),
                sites: vec![],
            });
            return Ok(refused_answer(&ask, refused, None));
        }
        _ => unreachable!("read_ask admits only REFACTOR_KINDS"),
    };
    // A record named through a second name (D46) gets the field where it is
    // declared.
    let mut record = (ask.module.clone(), ask.name.clone());
    let mut record_symbol = symbol.clone();
    if what == Subject::Member && kind == "alias" {
        let mut impl_args = json!({ "entity": decl_entity });
        if let Some(p) = &ask.path {
            impl_args["path"] = p.clone();
        }
        let named = run(server, "glyph_implementations", impl_args).ok().map(|a| str_of(&a, "declaration"));
        let target = named.filter(|d| !d.is_empty()).and_then(|d| {
            let s = run(server, "glyph_symbol", json!({ "entity": d })).ok()?;
            (str_of(&s, "kind") == "record").then_some((d, s))
        });
        let Some((d, s)) = target else {
            refused.push(Refusal {
                reason: format!("not a record: `{decl_entity}` is a second name for a type that is not a record."),
                sites: vec![],
            });
            return Ok(refused_answer(&ask, refused, None));
        };
        let (m, n) = d.split_once("::").map(|(m, n)| (m.to_string(), n.to_string())).unwrap_or_default();
        record = (m, n);
        record_symbol = s;
    }
    if what == Subject::Member {
        let has = record_symbol["fields"].as_array().into_iter().flatten().any(|f| f["name"] == ask.target.as_str());
        if has {
            refused.push(Refusal {
                reason: format!("collision: `{}::{}` already declares a field `{}`", record.0, record.1, ask.target),
                sites: vec![],
            });
            return Ok(refused_answer(&ask, refused, None));
        }
    }
    if what == Subject::Union {
        let has = symbol["variants"].as_array().into_iter().flatten().any(|v| v["name"] == ask.target.as_str());
        if has {
            refused.push(Refusal {
                reason: format!("invalid name: `{}` is already a variant of `{decl_entity}`", ask.target),
                sites: vec![],
            });
            return Ok(refused_answer(&ask, refused, None));
        }
    }
    let named = !(what == Subject::Signature && ask.remove_param.is_some());
    if let Some(why) = invalid_name(&ask.target, what).filter(|_| named) {
        refused.push(Refusal { reason: format!("invalid name: {why}"), sites: vec![] });
        return Ok(refused_answer(&ask, refused, None));
    }

    // Every project file has to be read for the edit list to be complete.
    let decl_abs = root.join(str_of(&symbol, "path"));
    let decl_abs = std::fs::canonicalize(&decl_abs).unwrap_or(decl_abs);
    let place = (crate::module_root_for(&decl_abs, &root), decl_abs);
    let unindexed = unindexed_files(server, &place, &root)?;
    if !unindexed.is_empty() {
        refused.push(Refusal {
            reason: "incomplete index: a project file does not parse or resolve, so the sites in it \
                     are unknown and the edit list cannot be complete."
                .to_string(),
            sites: unindexed,
        });
        return Ok(refused_answer(&ask, refused, None));
    }

    // The plan for the same change.
    // The verbose plan: the edits are written from each entry's range, and
    // `not_written` reads what its sources could not count.
    let mut plan_args = match ask.kind {
        "rename" => json!({ "entity": ask.entity, "change": "rename", "new_name": ask.target, "limit": PLAN_LIMIT, "verbose": true }),
        "add_variant" => json!({ "entity": ask.entity, "change": "add_variant", "variant": ask.target, "limit": PLAN_LIMIT, "verbose": true }),
        "add_member" => json!({ "entity": ask.entity, "change": "add_member", "field": ask.target, "limit": PLAN_LIMIT, "verbose": true }),
        _ => json!({ "entity": ask.entity, "change": "change_signature_type", "limit": PLAN_LIMIT, "verbose": true }),
    };
    if let Some(p) = &ask.path {
        plan_args["path"] = p.clone();
    }
    let plan = run(server, "glyph_plan", plan_args.clone())?;
    if plan["budget"]["cut"].as_u64().unwrap_or(0) > 0 {
        return Err("the plan for this change is longer than a refactor writes".to_string());
    }
    let entries: Vec<Value> = plan["plan"].as_array().cloned().unwrap_or_default();

    let mut files = Files::new(root.clone(), place.clone());
    let mut notes: BTreeMap<usize, String> = BTreeMap::new();
    let mut review: Vec<Value> = Vec::new();
    let mut wire: Option<Value> = None;
    let mut w = Written::default();

    match what {
        Subject::Union => {
            w = write_add_variant(&ask, server, &entries, &mut files, &mut notes, &mut refused, &mut review)?;
        }
        Subject::Member => {
            if !ask.optional {
                let uses = wire_uses(server, &root, &place, &record)?;
                if !uses.is_empty() {
                    let consequence = format!(
                        "`{}` crosses a boundary: its runtime check is used at the sites listed, directly or \
                         through a type that holds it. A required field `{}` makes data stored or sent without \
                         it fail that check, so it will no longer parse.",
                        record.1, ask.target
                    );
                    if ask.allow_wire_change {
                        wire = Some(json!({ "allowed": true, "consequence": consequence, "sites": uses }));
                    } else {
                        refused.push(Refusal {
                            reason: format!(
                                "wire change: {consequence} Pass `allow_wire_change` to write it anyway, or \
                                 `optional` for a field that may be absent."
                            ),
                            sites: uses,
                        });
                    }
                }
            }
            w = member::write_add_member(&ask, &record, server, &plan, &entries, &mut files, &mut notes, &mut refused, &mut review)?;
        }
        Subject::Signature => {
            w = signature::write_change_signature(&ask, &symbol, server, &plan, &entries, &mut files, &mut notes, &mut refused)?;
        }
        _ => {
            write_rename(&ask, what, server, &entries, &mut files, &mut notes, &mut refused)?;
            if matches!(what, Subject::Field | Subject::Variant) {
                let owner = match what {
                    Subject::Field => (ask.module.clone(), ask.name.clone()),
                    _ => owner_of(&symbol, &ask),
                };
                let uses = wire_uses(server, &root, &place, &owner)?;
                if !uses.is_empty() {
                    let consequence = format!(
                        "`{}` crosses a boundary: its runtime check is used at the sites listed, directly or \
                         through a type that holds it. Renaming `{}` changes the JSON keys and tag text the \
                         program reads and writes, so data stored or sent with the old name will no longer \
                         parse.",
                        owner.1,
                        ask.old()
                    );
                    if ask.allow_wire_change {
                        wire = Some(json!({ "allowed": true, "consequence": consequence, "sites": uses }));
                    } else {
                        refused.push(Refusal {
                            reason: format!("wire change: {consequence} Pass `allow_wire_change` to write it anyway."),
                            sites: uses,
                        });
                    }
                }
            }
            collisions(&ask, what, server, &place, &entries, &mut files, &mut refused)?;
        }
    }

    let extra = std::mem::take(&mut w.imports);
    // A new kind refused before it wrote anything answers as a refusal; one
    // refused part-way is not verified, since the tree it would verify is
    // not the change asked for.
    let new_kind = matches!(what, Subject::Member | Subject::Signature);
    if new_kind && !refused.is_empty() && files.by_path.values().all(|f| f.prims.is_empty()) {
        return Ok(refused_answer(&ask, refused, Some(&plan)));
    }
    let refused_early = new_kind && !refused.is_empty();

    // One edit per plan entry, at the entry's own range, or at the call or
    // parameter list the entry names (`change_signature`).
    let mut edits: Vec<Value> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let path = str_of(e, "path");
        let (s, t) = match w.widened.get(&i) {
            Some(r) => *r,
            None => files.offsets(&path, &e["range"])?,
        };
        let f = files.open(&path)?;
        let old = f.text[s..t].to_string();
        let new = apply(&f.text, s, t, &f.prims);
        let range = match w.widened.contains_key(&i) {
            true => lsp_range(f, s, t),
            false => e["range"].clone(),
        };
        let mut edit = json!({
            "path": path,
            "range": range,
            "old": old,
            "new": new,
            "plan_entry": {
                "index": i,
                "path": e["path"],
                "range": e["range"],
                "group": e["group"],
                "edit": e["edit"],
                "consequence": e["consequence"],
                "source": e["source"],
                "context": e["context"],
            },
        });
        if old == new {
            edit["unchanged"] = json!(notes.get(&i).cloned().unwrap_or_else(|| {
                "no text changes at this site: the edits inside it are their own entries".to_string()
            }));
        } else if let Some(n) = notes.get(&i) {
            edit["note"] = json!(n);
        }
        edits.push(edit);
    }
    for (path, (s, t), reason) in &extra {
        let f = files.open(path)?;
        edits.push(json!({
            "path": path,
            "range": lsp_range(f, *s, *t),
            "old": f.text[*s..*t],
            "new": apply(&f.text, *s, *t, &f.prims),
            "plan_entry": Value::Null,
            "reason": reason,
        }));
    }

    // Every replacement sits inside an edit the answer lists: a plan entry
    // or an import line. One that does not would be an edit outside the plan.
    let mut ranges: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for e in &edits {
        let path = str_of(e, "path");
        let r = files.offsets(&path, &e["range"])?;
        ranges.entry(path).or_default().push(r);
    }
    for (path, f) in &files.by_path {
        for p in &f.prims {
            let held = ranges.get(path).is_some_and(|rs| rs.iter().any(|(a, b)| *a <= p.start && p.end <= *b));
            if !held {
                return Err(format!(
                    "the patch would edit {path} at bytes {}..{}, which no plan entry and no import line holds",
                    p.start, p.end
                ));
            }
        }
    }

    // The patched tree, file by file.
    let changed: Vec<(String, String, String)> = files
        .by_path
        .iter()
        .filter(|(_, f)| !f.prims.is_empty())
        .map(|(p, f)| (p.clone(), f.text.clone(), apply(&f.text, 0, f.text.len(), &f.prims)))
        .collect();
    let patch: Vec<Value> = files
        .by_path
        .iter()
        .filter(|(_, f)| !f.prims.is_empty())
        .map(|(p, f)| json!({ "path": p, "diff": unified_diff(p, f) }))
        .collect();
    let file_list: Vec<Value> = changed
        .iter()
        .map(|(p, old, new)| json!({ "path": p, "hash": content_hash(old), "new_hash": content_hash(new) }))
        .collect();

    // What the patched tree reports, read in memory before anything is
    // written, beside what the tree reports now.
    let (verify, before) = match changed.is_empty() || refused_early {
        true => (Value::Null, Value::Null),
        false => {
            let paths: Vec<String> = changed.iter().map(|(p, _, _)| p.clone()).collect();
            let before = run(server, "glyph_verify", json!({ "paths": paths }))?;
            let overlay: BTreeMap<PathBuf, String> = changed
                .iter()
                .map(|(p, _, new)| {
                    let abs = root.join(p);
                    (std::fs::canonicalize(&abs).unwrap_or(abs), new.clone())
                })
                .collect();
            server.overlay = overlay;
            let after = run(server, "glyph_verify", json!({ "paths": paths }));
            server.overlay.clear();
            (after?, before)
        }
    };

    // The patched tree must report what the tree reports now, with the name
    // changed, plus one E0273 per written `todo` and nothing else.
    let writes_todo = matches!(ask.kind, "add_variant" | "add_member" | "change_signature");
    if !verify.is_null() {
        let new_ones = new_diagnostics(&before, &verify, &ask);
        let mut todos = 0usize;
        let mut other: Vec<Value> = Vec::new();
        // The written type's place in the patched text: every edit before it
        // in its file moves it.
        let type_at = w.type_at.as_ref().map(|(tpath, ts, te)| {
            let shift: isize = files.by_path.get(tpath).map_or(0, |f| {
                f.prims
                    .iter()
                    .filter(|p| p.end <= *ts && !(p.start == *ts && p.end == *ts))
                    .map(|p| p.new.len() as isize - (p.end - p.start) as isize)
                    .sum()
            });
            (tpath.clone(), (*ts as isize + shift) as usize, (*te as isize + shift) as usize)
        });
        for (path, d) in new_ones {
            if d["code"] == "E0273" && writes_todo {
                todos += 1;
                continue;
            }
            let at = d["range"]["start"]["offset"].as_u64().unwrap_or(0) as usize;
            if let Some((ppath, ps, pe)) = &type_at {
                if *ppath == path && *ps <= at && at <= *pe {
                    refused.push(Refusal {
                        reason: format!("{} does not resolve: {}", w.type_what, str_of(&d, "message")),
                        sites: vec![json!({ "path": path, "range": d["range"], "code": d["code"] })],
                    });
                    continue;
                }
            }
            other.push(json!({ "path": path, "code": d["code"], "message": d["message"], "range": d["range"] }));
        }
        if !other.is_empty() {
            refused.push(Refusal {
                reason: "the patched tree reports a diagnostic the tree does not report now, so the \
                         change is not the one it looks like (a reserved name, a collision, or a site \
                         the plan does not hold)."
                    .to_string(),
                sites: other,
            });
        }
        if writes_todo && todos != w.todos {
            refused.push(Refusal {
                reason: format!(
                    "the patched tree reports {todos} E0273 for {} written `todo` {}, where each is exactly one.",
                    w.todos,
                    if w.todos == 1 { "call" } else { "calls" }
                ),
                sites: vec![],
            });
        }
    }

    let refused_v: Vec<Value> = refused.iter().map(|r| json!({ "reason": r.reason, "sites": r.sites })).collect();
    let applies = refused.is_empty();
    let changing = edits.iter().filter(|e| e.get("unchanged").is_none()).count();
    let mut lines = vec![format!(
        "{} {} across {} {}, {} from the plan",
        changing,
        if changing == 1 { "edit" } else { "edits" },
        patch.len(),
        if patch.len() == 1 { "file" } else { "files" },
        entries.len(),
    )];
    if !extra.is_empty() {
        lines.push(format!("{} import {} the written arms need", extra.len(), if extra.len() == 1 { "line" } else { "lines" }));
    }
    match ask.kind {
        "add_variant" => lines.push(format!("{} `todo` {} to fill", w.todos, if w.todos == 1 { "arm" } else { "arms" })),
        "add_member" if !ask.optional => {
            lines.push(format!("{} `todo` {} to fill", w.todos, if w.todos == 1 { "field" } else { "fields" }))
        }
        "change_signature" if ask.remove_param.is_none() => {
            let in_tests: Vec<Value> = w.extra.get("in_tests").and_then(Value::as_array).cloned().unwrap_or_default();
            let total = w.todos + in_tests.len();
            lines.push(format!("{total} `todo` {} to fill", if total == 1 { "argument" } else { "arguments" }));
            for (context, place) in [("example", "in `@example` code"), ("doc_run", "in `@doc` `glyph @run` fences")] {
                let n = in_tests.iter().filter(|x| x["context"] == context).count();
                if n > 0 {
                    lines.push(format!("{n} `todo` {place}, reported by `glyph check` and not by `verify`"));
                }
            }
        }
        _ => {}
    }
    if !review.is_empty() {
        let what = match ask.kind {
            "add_member" => if review.len() == 1 { "implementation" } else { "implementations" },
            _ => if review.len() == 1 { "absorbing match" } else { "absorbing matches" },
        };
        lines.push(format!("{} {what} left for review", review.len()));
    }
    match applies {
        true => lines.push("nothing refused: `glyph refactor` writes this patch".to_string()),
        false => lines.push(format!(
            "{} {}: `glyph refactor` writes nothing",
            refused.len(),
            if refused.len() == 1 { "refusal" } else { "refusals" }
        )),
    }
    let mut answer = json!({
        "kind": ask.kind,
        "entity": ask.entity,
        "edits": edits,
        "patch": patch,
        "files": file_list,
        "refused": refused_v,
        "summary": {
            "applies": applies,
            "edits": edits.len(),
            "plan_entries": entries.len(),
            "files": patch.len(),
            "lines": lines,
        },
        "verify": verify,
        "plan": { "arguments": plan_args, "summary": plan["summary"], "not_counted": plan["not_counted"] },
        "guarantee": guarantee_pointer("glyph_refactor"),
    });
    match ask.kind {
        "rename" => answer["new_name"] = json!(ask.target),
        "add_variant" => {
            answer["variant"] = json!(ask.target);
            answer["review"] = json!(review);
            answer["not_written"] = not_written(&plan);
        }
        "add_member" => {
            answer["field"] = json!(ask.target);
            answer["type"] = json!(ask.ty);
            answer["optional"] = json!(ask.optional);
            answer["review"] = json!(review);
        }
        _ => {}
    }
    for (k, v) in std::mem::take(&mut w.extra) {
        answer[k] = v;
    }
    if let Some(w) = wire {
        answer["wire_change"] = w;
    }
    // The call to make once the patch is written, for the files it writes.
    let written: Vec<String> = file_list.iter().map(|f| str_of(f, "path")).collect();
    match (applies, verify_next(&written)) {
        (true, Some(next)) => answer["next"] = next,
        (false, _) => answer["next_absent"] = json!("the patch is refused, so nothing is written to check"),
        (true, None) => answer["next_absent"] = json!("the patch changes no file, so there is nothing to check"),
    }
    if verify.is_null() {
        answer["verify_absent"] = match refused_early {
            true => json!("the change was refused, so the patched tree was not verified"),
            false => json!("the patch changes no file, so there is nothing to verify"),
        };
    }
    Ok(answer)
}

/// The answer for a refusal made before any edit was worked out.
fn refused_answer(ask: &Ask, refused: Vec<Refusal>, plan: Option<&Value>) -> Value {
    json!({
        "kind": ask.kind,
        "entity": ask.entity,
        "edits": [],
        "patch": [],
        "files": [],
        "refused": refused.iter().map(|r| json!({ "reason": r.reason, "sites": r.sites })).collect::<Vec<_>>(),
        "summary": {
            "applies": false,
            "edits": 0,
            "plan_entries": plan.map(|p| p["plan"].as_array().map_or(0, Vec::len)),
            "files": 0,
            "lines": [format!("refused before any edit: {}", refused.first().map(|r| r.reason.as_str()).unwrap_or_default())],
        },
        "verify": Value::Null,
        "verify_absent": "the change was refused before a patch existed",
        "next_absent": "the patch is refused, so nothing is written to check",
    })
}

/// The tests whose `match` the plan could not list, from its `not_counted`:
/// a new variant needs an arm there too, and no source names the site.
fn not_written(plan: &Value) -> Value {
    let mut out = Vec::new();
    for n in plan["not_counted"].as_array().into_iter().flatten() {
        if n["what"] == "tests" {
            for t in n["tests"].as_array().into_iter().flatten() {
                out.push(json!({
                    "path": t["path"],
                    "declaration": t["declaration"],
                    "context": t["context"],
                    "line": t["line"],
                    "why": "a `match` inside a test the example gate runs: the plan's sources do not type it, so no edit is written there. Read it and add the arm if it matches on this union.",
                }));
            }
        }
    }
    json!(out)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Subject {
    Function,
    Const,
    Type,
    Variant,
    Field,
    Union,
    /// `add_member`: the new field's name.
    Member,
    /// `change_signature`: the added parameter's name.
    Signature,
}

/// Why `name` cannot be the new name, if it cannot.
fn invalid_name(name: &str, what: Subject) -> Option<String> {
    let mut chars = name.chars();
    let ident = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ident {
        return Some(format!("`{name}` is not a Glyph identifier"));
    }
    if glyph_lexer::keywords().any(|k| k == name) {
        return Some(format!("`{name}` is a reserved word"));
    }
    if name.starts_with("__") {
        return Some(format!("`{name}` begins with `__`, which belongs to the compiler (D95)"));
    }
    if build_prelude().lookup(name).is_some() {
        return Some(format!("`{name}` is a prelude name, which the new declaration would shadow"));
    }
    let pascal = name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && !name.contains('_');
    let snake = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    let screaming = name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    let (ok, rule) = match what {
        Subject::Type | Subject::Variant | Subject::Union => (pascal, "PascalCase, as a type or a variant is"),
        Subject::Function | Subject::Field | Subject::Member => (snake, "snake_case, as a function or a field is"),
        Subject::Signature => (snake, "snake_case, as a parameter is"),
        Subject::Const => (snake || screaming, "snake_case or SCREAMING_SNAKE_CASE, as a `const` is"),
    };
    (!ok).then(|| format!("`{name}` is not {rule}"))
}

/// The project files that do not parse or resolve.
fn unindexed_files(server: &mut Server, place: &(PathBuf, PathBuf), root: &Path) -> Result<Vec<Value>, String> {
    let project = server.project(&place.0, &place.1);
    let db = &project.db;
    let mut out = Vec::new();
    for (fpath, entry) in project.searched() {
        let why = if glyph_db::parse_module(db, entry.file).module().is_none() {
            "the file does not parse"
        } else if glyph_db::resolve(db, entry.file).resolved().is_none() {
            "the file does not resolve"
        } else {
            continue;
        };
        out.push(json!({ "path": display_path(root, fpath), "why": why }));
    }
    Ok(out)
}

/// The union a variant belongs to, as `(module, name)`.
fn owner_of(symbol: &Value, ask: &Ask) -> (String, String) {
    let owner = str_of(symbol, "owner");
    match owner.split_once("::") {
        Some((m, n)) => (m.to_string(), n.to_string()),
        None => (ask.module.clone(), ask.name.clone()),
    }
}

/// The diagnostics `after` reports that `before` does not, compared by file,
/// code and message with the old name read as the new one.
fn new_diagnostics(before: &Value, after: &Value, ask: &Ask) -> Vec<(String, Value)> {
    let key = |path: &str, d: &Value, rename: bool| -> String {
        let mut message = str_of(d, "message");
        if rename && ask.kind == "rename" {
            message = replace_word(&message, ask.old(), &ask.target);
        }
        format!("{path}\u{0}{}\u{0}{message}", str_of(d, "code"))
    };
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for f in before["files"].as_array().into_iter().flatten() {
        let path = str_of(f, "path");
        for d in f["diagnostics"].as_array().into_iter().flatten() {
            *seen.entry(key(&path, d, true)).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for f in after["files"].as_array().into_iter().flatten() {
        let path = str_of(f, "path");
        for d in f["diagnostics"].as_array().into_iter().flatten() {
            match seen.get_mut(&key(&path, d, false)) {
                Some(n) if *n > 0 => *n -= 1,
                _ => out.push((path.clone(), d.clone())),
            }
        }
    }
    out
}

/// `text` with every whole-word `old` replaced by `new`.
fn replace_word(text: &str, old: &str, new: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(old) {
        let before_ok = rest[..i].chars().next_back().is_none_or(|c| !is_word(c));
        let after_ok = rest[i + old.len()..].chars().next().is_none_or(|c| !is_word(c));
        out.push_str(&rest[..i]);
        out.push_str(if before_ok && after_ok { new } else { old });
        rest = &rest[i + old.len()..];
    }
    out.push_str(rest);
    out
}

// ============================================================================
// rename
// ============================================================================

/// The identifier tokens of `text` spelled `name`, as byte ranges of `text`.
fn name_tokens(text: &str, name: &str) -> Option<Vec<(usize, usize)>> {
    let tokens = glyph_lexer::tokenize(text).ok()?;
    Some(
        tokens
            .iter()
            .filter(|t| match &t.token {
                glyph_lexer::Token::Identifier(n) => n.as_ref() == name,
                other => other.as_field_name() == Some(name),
            })
            .map(|t| (t.span.start as usize, t.span.end as usize))
            .collect(),
    )
}

fn write_rename(
    ask: &Ask,
    what: Subject,
    server: &mut Server,
    entries: &[Value],
    files: &mut Files,
    notes: &mut BTreeMap<usize, String>,
    refused: &mut Vec<Refusal>,
) -> Result<(), String> {
    let old = ask.old().to_string();
    let new = ask.target.clone();
    // Smallest range first, so a site that holds other sites (a `match`
    // whose arms name a variant) is read after the sites inside it.
    let mut order: Vec<(usize, usize, usize)> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let path = str_of(e, "path");
        let (s, t) = files.offsets(&path, &e["range"])?;
        order.push((t - s, i, s));
    }
    order.sort();
    for (_, i, _) in order {
        let e = &entries[i];
        let path = str_of(e, "path");
        let (s, t) = files.offsets(&path, &e["range"])?;
        let f = files.open(&path)?;
        if f.prims.iter().any(|p| s <= p.start && p.end <= t) {
            continue;
        }
        let text = f.text[s..t].to_string();
        if text == old {
            files.add(&path, Prim { start: s, end: t, new: new.clone() })?;
            continue;
        }
        if what == Subject::Field && e["group"] == "implementation" {
            match literal_key(&text, &old) {
                Some((ks, ke)) => files.add(&path, Prim { start: s + ks, end: s + ke, new: new.clone() })?,
                None => {
                    notes.insert(
                        i,
                        format!("this record literal writes no `{old}` key of its own (it spreads the value in), so there is nothing to rename here"),
                    );
                }
            }
            continue;
        }
        if e["consequence"] == "SAFE" {
            notes.insert(i, "the plan's source proved this site unaffected, so no text changes".to_string());
            continue;
        }
        match name_tokens(&text, &old) {
            Some(found) if found.len() == 1 => {
                let (a, b) = found[0];
                files.add(&path, Prim { start: s + a, end: s + b, new: new.clone() })?;
            }
            Some(found) if found.is_empty() => {
                notes.insert(i, format!("`{old}` is not written at this site, so no text changes"));
            }
            _ => refused.push(Refusal {
                reason: format!(
                    "the plan names this site as a whole and `{old}` is written more than once in it, so \
                     which occurrence is the entity is not decided"
                ),
                sites: vec![site(&path, &e["range"])],
            }),
        }
    }
    if what == Subject::Field {
        for (path, range, form) in pattern_sites(server, &files.root, &files.place.clone(), &ask.module, &ask.name, &old)? {
            refused.push(Refusal {
                reason: format!(
                    "a pattern destructures `{old}` here ({form}). Glyph can keep the binding under its \
                     old name (`{{ {new}: {old} }}`), but the plan for this rename does not list pattern \
                     sites (G860), so writing it would be an edit outside the plan. Rename the field by \
                     hand at this site, or after G860 is fixed."
                ),
                sites: vec![site(&path, &range)],
            });
        }
    }
    Ok(())
}

/// The key `name` written at the top level of the record literal `text`, as
/// a byte range of `text`.
fn literal_key(text: &str, name: &str) -> Option<(usize, usize)> {
    let tokens = glyph_lexer::tokenize(text).ok()?;
    let mut depth = 0i32;
    for (i, t) in tokens.iter().enumerate() {
        match &t.token {
            glyph_lexer::Token::LBrace | glyph_lexer::Token::LParen | glyph_lexer::Token::LBracket => depth += 1,
            glyph_lexer::Token::RBrace | glyph_lexer::Token::RParen | glyph_lexer::Token::RBracket => depth -= 1,
            tok if depth == 1 => {
                let is_name = match tok {
                    glyph_lexer::Token::Identifier(n) => n.as_ref() == name,
                    glyph_lexer::Token::String(s) => s == name,
                    other => other.as_field_name() == Some(name),
                };
                if is_name && matches!(tokens.get(i + 1).map(|n| &n.token), Some(glyph_lexer::Token::Colon)) {
                    return Some((t.span.start as usize, t.span.end as usize));
                }
            }
            _ => {}
        }
    }
    None
}

/// Every object pattern over the record `module::record` that names `field`,
/// read off each file's type map: the checker records the type of a pattern
/// at its span.
fn pattern_sites(
    server: &mut Server,
    root: &Path,
    place: &(PathBuf, PathBuf),
    module: &str,
    record: &str,
    field: &str,
) -> Result<Vec<(String, Value, &'static str)>, String> {
    let mut out = Vec::new();
    {
        let (project_root, decl) = place.clone();
        let project = server.project(&project_root, &decl);
        let db = &project.db;
        for (fpath, entry) in project.searched() {
            let parsed = glyph_db::parse_module(db, entry.file);
            let Some(ast) = parsed.module() else { continue };
            let types = glyph_db::type_map(db, entry.file);
            let tm = types.type_map();
            let text = entry.file.source_text(db);
            let index = LineIndex::new(text);
            let is_record = |ty: &Ty| -> bool {
                let base = match ty {
                    Ty::App { base, .. } => base.as_ref(),
                    other => other,
                };
                match base {
                    Ty::Imported { module: m, name } => m.as_str() == module && name.as_ref() == record,
                    Ty::Named { path, .. } => entry.module_path == module && path.last().is_some_and(|n| n.as_ref() == record),
                    _ => false,
                }
            };
            let mut patterns: Vec<&glyph_ast::Pattern> = Vec::new();
            hierarchy::each_expr(ast, &mut |e| {
                if let Expr::Match { arms, .. } = e {
                    for arm in arms {
                        patterns.push(&arm.pattern);
                    }
                }
            });
            let mut stack = patterns;
            while let Some(p) = stack.pop() {
                match p {
                    glyph_ast::Pattern::Object { fields, span } => {
                        if is_record(tm.get(*span)) {
                            for pf in fields.iter().filter(|pf| pf.key.as_ref() == field) {
                                let s = pf.span.start as usize;
                                let e = s + field.len();
                                let (sl, sc) = index.position(text, s);
                                let (el, ec) = index.position(text, e);
                                let form = if pf.pattern.is_none() { "it binds the field's own name" } else { "it names the field as a key" };
                                out.push((
                                    display_path(root, fpath),
                                    json!({ "start": { "line": sl, "character": sc }, "end": { "line": el, "character": ec } }),
                                    form,
                                ));
                            }
                        }
                        for pf in fields {
                            if let Some(sub) = &pf.pattern {
                                stack.push(sub);
                            }
                        }
                    }
                    glyph_ast::Pattern::Constructor { args, .. } => stack.extend(args.iter()),
                    glyph_ast::Pattern::Array { elements, rest, .. } => {
                        stack.extend(elements.iter());
                        if let Some(r) = rest {
                            stack.push(r);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

/// Sites where the new name would shadow, or be shadowed by, another name.
fn collisions(
    ask: &Ask,
    what: Subject,
    server: &mut Server,
    place: &(PathBuf, PathBuf),
    entries: &[Value],
    files: &mut Files,
    refused: &mut Vec<Refusal>,
) -> Result<(), String> {
    let new = ask.target.as_str();
    let root = files.root.clone();
    let decl_entry = entries.iter().find(|e| e["group"] == "declaration");
    let decl_path = decl_entry.map(|e| str_of(e, "path")).unwrap_or_default();
    let project = server.project(&place.0, &place.1);
    let db = &project.db;
    let mut modules: BTreeMap<String, (String, Arc<glyph_ast::Module>)> = BTreeMap::new();
    for (fpath, entry) in project.searched() {
        let parsed = glyph_db::parse_module(db, entry.file);
        if let Some(m) = parsed.module() {
            modules.insert(entry.module_path.clone(), (display_path(&root, fpath), Arc::new(m.clone())));
        }
    }
    let Some((_, declaring)) = modules.get(&ask.module) else { return Ok(()) };

    if what == Subject::Field {
        let has = declaring.items.iter().any(|d| match d {
            glyph_ast::Decl::Type(t) if t.name.as_ref() == ask.name => match &t.body {
                glyph_ast::TypeExpr::Record { fields, .. } => fields.iter().any(|f| f.name.as_ref() == new),
                _ => false,
            },
            _ => false,
        });
        if has {
            refused.push(Refusal {
                reason: format!("collision: `{}` already declares a field `{new}`", ask.name),
                sites: decl_entry.map(|e| vec![site(&decl_path, &e["range"])]).unwrap_or_default(),
            });
        }
        return Ok(());
    }

    // The declaring module's own top-level names, variants included.
    if let Some(why) = module_name_taken(declaring, new) {
        refused.push(Refusal {
            reason: format!("collision: `{}` {why}", ask.module),
            sites: decl_entry.map(|e| vec![site(&decl_path, &e["range"])]).unwrap_or_default(),
        });
    }
    // Every module that imports the entity by name binds the new name too.
    for (module, (path, m)) in &modules {
        if module == &ask.module {
            continue;
        }
        let imports_it = m.items.iter().any(|d| match d {
            glyph_ast::Decl::Import(i) => {
                module_segments(&i.path) == ask.module
                    && matches!(&i.kind, glyph_ast::ImportKind::Named(names) if names.iter().any(|n| n.as_ref() == ask.old()))
            }
            _ => false,
        });
        if imports_it {
            if let Some(why) = module_name_taken(m, new) {
                refused.push(Refusal {
                    reason: format!("collision: `{module}` imports `{}` by name and {why}", ask.old()),
                    sites: vec![json!({ "path": path })],
                });
            }
        }
    }
    // A local name inside the declaration that holds a site.
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for e in entries.iter().filter(|e| e["group"] != "declaration") {
        let enclosing = str_of(e, "enclosing");
        let path = str_of(e, "path");
        let Some((module, decl)) = enclosing.split_once("::") else { continue };
        if !seen.insert((path.clone(), enclosing.clone())) {
            continue;
        }
        let Some((_, m)) = modules.get(module) else { continue };
        let Some(d) = m.items.iter().find(|d| d.name().is_some_and(|n| n.as_ref() == decl)) else { continue };
        let span = d.span();
        let f = files.open(&path)?;
        let Some(text) = f.text.get(span.start as usize..span.end as usize) else { continue };
        let Ok(tokens) = glyph_lexer::tokenize(text) else { continue };
        let local = tokens.iter().enumerate().any(|(i, t)| {
            matches!(&t.token, glyph_lexer::Token::Identifier(n) if n.as_ref() == new)
                && !matches!(i.checked_sub(1).map(|j| &tokens[j].token), Some(glyph_lexer::Token::Dot))
        });
        if local {
            refused.push(Refusal {
                reason: format!(
                    "collision: `{enclosing}` already writes a name `{new}`, which a renamed reference \
                     there would shadow or be shadowed by"
                ),
                sites: vec![site(&path, &e["range"])],
            });
        }
    }
    Ok(())
}

/// Why `module` already has `name` at its top level, if it does.
fn module_name_taken(module: &glyph_ast::Module, name: &str) -> Option<String> {
    for d in &module.items {
        match d {
            glyph_ast::Decl::Import(i) => {
                let binds = match &i.kind {
                    glyph_ast::ImportKind::Named(names) => names.iter().any(|n| n.as_ref() == name),
                    glyph_ast::ImportKind::Namespace => i.path.segments.last().is_some_and(|s| s.as_ref() == name),
                    glyph_ast::ImportKind::Aliased(a) | glyph_ast::ImportKind::Default(a) => a.as_ref() == name,
                };
                if binds {
                    return Some(format!("already imports a name `{name}`"));
                }
            }
            glyph_ast::Decl::Type(t) => {
                if t.name.as_ref() == name {
                    return Some(format!("already declares `{name}`"));
                }
                if let glyph_ast::TypeExpr::Union { variants, .. } = &t.body {
                    if variants.iter().any(|v| v.name.as_ref() == name) {
                        return Some(format!("already has a variant `{name}` (of `{}`)", t.name));
                    }
                }
            }
            other => {
                if other.name().is_some_and(|n| n.as_ref() == name) {
                    return Some(format!("already declares `{name}`"));
                }
            }
        }
    }
    None
}

// ============================================================================
// Where a type crosses a boundary
// ============================================================================

/// The sites whose runtime check reaches `owner`: a `T.parse`, `T.is` or
/// `T.schema`, a `json.parse<T>`, or an `is T` pattern, where `T` is `owner`
/// or a type that holds it through a field, a payload, a type argument or a
/// second name.
fn wire_uses(server: &mut Server, root: &Path, place: &(PathBuf, PathBuf), owner: &(String, String)) -> Result<Vec<Value>, String> {
    let project = server.project(&place.0, &place.1);
    let db = &project.db;
    struct Mod {
        path: String,
        ast: glyph_ast::Module,
    }
    let mut mods: BTreeMap<String, Mod> = BTreeMap::new();
    let mut uses: Vec<DescriptorUse> = Vec::new();
    for (fpath, entry) in project.searched() {
        let parsed = glyph_db::parse_module(db, entry.file);
        let Some(ast) = parsed.module() else { continue };
        let own = entry.file.source_text(db);
        let gate = glyph_db::test_view(db, entry.file);
        let text = gate.text(own);
        let shown = display_path(root, fpath);
        let Ok(tokens) = glyph_lexer::tokenize(text) else { continue };
        for (s, e, ns, ty) in descriptor_uses(&tokens) {
            let (s, e) = match gate.region_of(s as u32, e as u32) {
                Some(r) => match r.map(s as u32, e as u32) {
                    Some((a, b)) => (a as usize, b as usize),
                    None => continue,
                },
                None if s < own.len() => (s, e),
                None => continue,
            };
            if let Some(key) = resolve_type_name(ast, &entry.module_path, ns.as_deref(), &ty) {
                uses.push((shown.clone(), own.to_string(), s, e, key));
            }
        }
        mods.insert(entry.module_path.clone(), Mod { path: shown, ast: ast.clone() });
    }
    // What each declared type holds.
    let mut holds: BTreeMap<(String, String), Vec<(String, String)>> = BTreeMap::new();
    for (module, m) in &mods {
        let _ = &m.path;
        for d in &m.ast.items {
            if let glyph_ast::Decl::Type(t) = d {
                let mut names: Vec<(Option<String>, String)> = Vec::new();
                type_names(&t.body, &mut names);
                let keys = names
                    .iter()
                    .filter_map(|(ns, n)| resolve_type_name(&m.ast, module, ns.as_deref(), n))
                    .collect();
                holds.insert((module.clone(), t.name.to_string()), keys);
            }
        }
    }
    let reaches = |from: &(String, String)| -> bool {
        let mut seen = BTreeSet::new();
        let mut stack = vec![from.clone()];
        while let Some(k) = stack.pop() {
            if &k == owner {
                return true;
            }
            if seen.insert(k.clone()) {
                stack.extend(holds.get(&k).into_iter().flatten().cloned());
            }
        }
        false
    };
    let mut out = Vec::new();
    for (path, text, s, e, key) in uses {
        if reaches(&key) {
            let index = LineIndex::new(&text);
            let (sl, sc) = index.position(&text, s);
            let (el, ec) = index.position(&text, e);
            out.push(json!({
                "path": path,
                "range": { "start": { "line": sl, "character": sc }, "end": { "line": el, "character": ec } },
                "checks": format!("{}::{}", key.0, key.1),
                "text": text[s..e],
            }));
        }
    }
    Ok(out)
}

/// One descriptor use: the file, its text, the byte range and the type it
/// checks.
type DescriptorUse = (String, String, usize, usize, (String, String));

/// The descriptor uses in a token stream: `(start, end, namespace, type)`.
fn descriptor_uses(tokens: &[glyph_lexer::Spanned<glyph_lexer::Token>]) -> Vec<(usize, usize, Option<String>, String)> {
    use glyph_lexer::Token as T;
    let ident = |i: usize| -> Option<&str> {
        match tokens.get(i).map(|t| &t.token) {
            Some(T::Identifier(n)) => Some(n.as_ref()),
            _ => None,
        }
    };
    let is = |i: usize, tok: &T| tokens.get(i).map(|t| &t.token) == Some(tok);
    let upper = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_uppercase());
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        // `T.parse`, `T.is`, `T.schema`, and `ns.T.parse`.
        if let (Some(t), true, Some(m)) = (ident(i), is(i + 1, &T::Dot), ident(i + 2).or_else(|| match tokens.get(i + 2).map(|t| &t.token) { Some(T::Is) => Some("is"), _ => None })) {
            if upper(t) && matches!(m, "parse" | "is" | "schema") {
                let ns = (i >= 2 && is(i - 1, &T::Dot)).then(|| ident(i - 2).map(str::to_string)).flatten();
                let start = if ns.is_some() { tokens[i - 2].span.start } else { tokens[i].span.start };
                out.push((start as usize, tokens[i + 2].span.end as usize, ns, t.to_string()));
            }
        }
        // `json.parse<...>`: every type named in the type arguments.
        if ident(i) == Some("json") && is(i + 1, &T::Dot) && ident(i + 2) == Some("parse") && is(i + 3, &T::LAngle) {
            let mut depth = 0i32;
            let mut j = i + 3;
            while j < tokens.len() {
                match &tokens[j].token {
                    T::LAngle => depth += 1,
                    T::RAngle => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    T::Identifier(n) if upper(n) => {
                        let ns = is(j - 1, &T::Dot).then(|| ident(j - 2).map(str::to_string)).flatten();
                        out.push((tokens[i].span.start as usize, tokens[j].span.end as usize, ns, n.to_string()));
                    }
                    _ => {}
                }
                j += 1;
            }
        }
        // `is T` in a pattern.
        if is(i, &T::Is) {
            if let Some(t) = ident(i + 1) {
                if upper(t) {
                    let (ns, ty, end) = match (is(i + 2, &T::Dot), ident(i + 3)) {
                        (true, Some(inner)) if upper(inner) => (Some(t.to_string()), inner.to_string(), tokens[i + 3].span.end),
                        _ => (None, t.to_string(), tokens[i + 1].span.end),
                    };
                    out.push((tokens[i].span.start as usize, end as usize, ns, ty));
                }
            }
        }
    }
    out
}

/// Every type name a type expression writes, with its namespace.
fn type_names(t: &glyph_ast::TypeExpr, out: &mut Vec<(Option<String>, String)>) {
    use glyph_ast::TypeExpr as X;
    match t {
        X::Path { segments, .. } => match segments.as_slice() {
            [n] => out.push((None, n.to_string())),
            [ns, n] => out.push((Some(ns.to_string()), n.to_string())),
            _ => {}
        },
        X::Generic { base, args, .. } => {
            type_names(base, out);
            for a in args {
                type_names(a, out);
            }
        }
        X::Record { fields, .. } => {
            for f in fields {
                type_names(&f.ty, out);
            }
        }
        X::Union { variants, .. } => {
            for v in variants {
                if let Some(p) = &v.payload {
                    type_names(p, out);
                }
            }
        }
        X::Fn { .. } | X::Extern { .. } | X::StringLiteralUnion { .. } | X::TypeOf { .. } => {}
    }
}

/// The declaration a type name written in `module` names, as `(module, name)`.
fn resolve_type_name(ast: &glyph_ast::Module, module: &str, ns: Option<&str>, name: &str) -> Option<(String, String)> {
    match ns {
        Some(ns) => ast.items.iter().find_map(|d| match d {
            glyph_ast::Decl::Import(i) => {
                let binds = match &i.kind {
                    glyph_ast::ImportKind::Namespace => i.path.segments.last().is_some_and(|s| s.as_ref() == ns),
                    glyph_ast::ImportKind::Aliased(a) => a.as_ref() == ns,
                    _ => false,
                };
                binds.then(|| (module_segments(&i.path), name.to_string()))
            }
            _ => None,
        }),
        None => {
            let local = ast
                .items
                .iter()
                .any(|d| matches!(d, glyph_ast::Decl::Type(t) if t.name.as_ref() == name));
            if local {
                return Some((module.to_string(), name.to_string()));
            }
            ast.items.iter().find_map(|d| match d {
                glyph_ast::Decl::Import(i) => match &i.kind {
                    glyph_ast::ImportKind::Named(names) if names.iter().any(|n| n.as_ref() == name) => {
                        Some((module_segments(&i.path), name.to_string()))
                    }
                    _ => None,
                },
                _ => None,
            })
        }
    }
}

// ============================================================================
// add_variant
// ============================================================================

/// What a kind's writer worked out beyond the primitives it added.
#[derive(Default)]
struct Written {
    /// Import lines a written edit needs: the file, the line's byte range,
    /// and why.
    imports: Vec<(String, (usize, usize), String)>,
    /// The `todo` calls written where `glyph_verify` checks them, each one
    /// E0273.
    todos: usize,
    /// Where a written type sits in the original text, so a diagnostic there
    /// is read as that type not resolving.
    type_at: Option<(String, usize, usize)>,
    /// What `type_at` holds, as the refusal names it.
    type_what: &'static str,
    /// The byte range an entry's edit covers when it is wider than the
    /// entry's own range: the parameter list or the call it names.
    widened: BTreeMap<usize, (usize, usize)>,
    /// Keys the kind adds to the answer.
    extra: serde_json::Map<String, Value>,
}

/// The LSP range of `text[s..e]` in a file of the patch.
fn lsp_range(f: &FileEdit, s: usize, e: usize) -> Value {
    let (sl, sc) = f.index.position(&f.text, s);
    let (el, ec) = f.index.position(&f.text, e);
    json!({ "start": { "line": sl, "character": sc }, "end": { "line": el, "character": ec } })
}

fn write_add_variant(
    ask: &Ask,
    server: &mut Server,
    entries: &[Value],
    files: &mut Files,
    notes: &mut BTreeMap<usize, String>,
    refused: &mut Vec<Refusal>,
    review: &mut Vec<Value>,
) -> Result<Written, String> {
    let variant = ask.target.clone();
    if matches!(ask.name.as_str(), "Option" | "Result") {
        refused.push(Refusal { reason: format!("not owned: `{}` is the prelude's", ask.name), sites: vec![] });
    }
    let root = files.root.clone();
    let mut written = Written { type_what: "the payload type", ..Written::default() };
    let mut asts: BTreeMap<String, glyph_ast::Module> = BTreeMap::new();
    let mut module_of: BTreeMap<String, String> = BTreeMap::new();
    {
        let place = files.place.clone();
        let project = server.project(&place.0, &place.1);
        let db = &project.db;
        for (fpath, entry) in project.searched() {
            if let Some(m) = glyph_db::parse_module(db, entry.file).module() {
                let shown = display_path(&root, fpath);
                asts.insert(shown.clone(), m.clone());
                module_of.insert(shown, entry.module_path.clone());
            }
        }
    }
    let note = format!("write the {variant} arm");
    let mut import_added: BTreeSet<String> = BTreeSet::new();
    let union_variants: Vec<String> = asts
        .values()
        .flat_map(|m| m.items.iter())
        .find_map(|d| match d {
            glyph_ast::Decl::Type(t) if t.name.as_ref() == ask.name => match &t.body {
                glyph_ast::TypeExpr::Union { variants, .. } => Some(variants.iter().map(|v| v.name.to_string()).collect()),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or_default();

    for (i, e) in entries.iter().enumerate() {
        let path = str_of(e, "path");
        let (s, t) = files.offsets(&path, &e["range"])?;
        let Some(ast) = asts.get(&path).cloned() else {
            return Err(format!("{path} holds a plan entry and does not parse"));
        };
        if e["group"] == "declaration" {
            let decl = ast.items.iter().find_map(|d| match d {
                glyph_ast::Decl::Type(td) if td.name.as_ref() == ask.name => Some(td),
                _ => None,
            });
            let Some(glyph_ast::TypeExpr::Union { variants, span: uspan }) = decl.map(|d| &d.body) else {
                return Err(format!("the declaration of `{}` in {path} is not a union", ask.name));
            };
            let last = variants.last().ok_or("a union with no variants")?;
            let f = files.open(&path)?;
            let multi = f.text[uspan.start as usize..last.span.start as usize].contains('\n');
            let line_start = f.text[..last.span.start as usize].rfind('\n').map_or(0, |n| n + 1);
            let lead = &f.text[line_start..last.span.start as usize];
            let indent: String = lead.chars().take_while(|c| c.is_whitespace()).collect();
            let shape = match &ask.payload {
                Some(p) => format!("{variant}({p})"),
                None => variant.clone(),
            };
            let text = match multi {
                true => format!("\n{indent}| {shape}"),
                false => format!(" | {shape}"),
            };
            // A variant's span stops before its payload's closing paren.
            let mut at = last.span.end as usize;
            if last.payload.is_some() {
                let mut depth = 0i32;
                for (k, c) in f.text[last.span.start as usize..].char_indices() {
                    match c {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                at = last.span.start as usize + k + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if ask.payload.is_some() {
                written.type_at = Some((path.clone(), at, at + text.len()));
            }
            files.add(&path, Prim { start: at, end: at, new: text })?;
            continue;
        }
        let consequence = str_of(e, "consequence");
        match consequence.as_str() {
            "WILL_FAIL" | "ABSORBS" => {}
            "SAFE" => {
                notes.insert(i, "the plan's source proved this site unaffected, so no text changes".to_string());
                continue;
            }
            other => {
                refused.push(Refusal {
                    reason: format!(
                        "the plan states `{other}` here: the compiler concluded nothing about this match, so \
                         whether it needs an arm for `{variant}` is not known"
                    ),
                    sites: vec![site(&path, &e["range"])],
                });
                continue;
            }
        }
        let mut found: Option<&Expr> = None;
        hierarchy::each_expr(&ast, &mut |x| {
            if let Expr::Match { span, .. } = x {
                if span.start as usize == s && span.end as usize == t && found.is_none() {
                    found = Some(x);
                }
            }
        });
        let Some(Expr::Match { arms, .. }) = found else {
            refused.push(Refusal {
                reason: "the plan names this site and it is not a `match` this refactor can read".to_string(),
                sites: vec![site(&path, &e["range"])],
            });
            continue;
        };
        if consequence == "ABSORBS" && ask.leave_absorbing {
            notes.insert(i, format!("left as it is (`leave_absorbing`): the catch-all takes `{variant}`; listed under `review`"));
            review.push(json!({ "path": path, "range": e["range"], "enclosing": e["enclosing"], "why": "this match keeps compiling and its catch-all takes the new variant" }));
            continue;
        }
        let f = files.open(&path)?;
        let head = |p: &glyph_ast::Pattern| -> Option<(String, String)> {
            let (name, span) = match p {
                glyph_ast::Pattern::Ident { name, span } => (name.to_string(), *span),
                glyph_ast::Pattern::Constructor { path, span, .. } => (path.last()?.to_string(), *span),
                _ => return None,
            };
            if !union_variants.contains(&name) {
                return None;
            }
            let ptext = &f.text[span.start as usize..span.end as usize];
            let cut = ptext.split('(').next().unwrap_or(ptext);
            let prefix = cut.rsplit_once('.').map(|(a, _)| format!("{a}.")).unwrap_or_default();
            Some((name, prefix))
        };
        let Some((_, prefix)) = arms.iter().find_map(|a| head(&a.pattern)) else {
            refused.push(Refusal {
                reason: format!(
                    "this match names no variant of `{}` in its own arms: it reaches the union through a \
                     payload, and its arm for `{variant}` is written by hand",
                    ask.name
                ),
                sites: vec![site(&path, &e["range"])],
            });
            continue;
        };
        let arm = match &ask.payload {
            Some(_) => format!("{prefix}{variant}(_) => todo(\"{note}\")"),
            None => format!("{prefix}{variant} => todo(\"{note}\")"),
        };
        let first = arms.first().ok_or("a match with no arms")?;
        let last = arms.last().ok_or("a match with no arms")?;
        let multi = f.text[s..first.span.start as usize].contains('\n');
        let indent_of = |at: usize| -> String {
            let ls = f.text[..at].rfind('\n').map_or(0, |n| n + 1);
            f.text[ls..at].chars().take_while(|c| c.is_whitespace()).collect()
        };
        let catch_all = arms.iter().find(|a| match &a.pattern {
            glyph_ast::Pattern::Else { .. } | glyph_ast::Pattern::Wildcard { .. } => true,
            glyph_ast::Pattern::Ident { name, .. } => !glyph_ast::is_variant_shaped(name),
            _ => false,
        });
        let prim = match (consequence.as_str(), catch_all) {
            ("ABSORBS", Some(c)) => {
                let at = c.span.start as usize;
                let text = match multi {
                    true => format!("{arm},\n{}", indent_of(at)),
                    false => format!("{arm}, "),
                };
                Prim { start: at, end: at, new: text }
            }
            ("ABSORBS", None) => {
                refused.push(Refusal {
                    reason: "the plan says this match absorbs the new variant and no arm of it is a catch-all \
                             this refactor can place the new arm before"
                        .to_string(),
                    sites: vec![site(&path, &e["range"])],
                });
                continue;
            }
            _ => {
                let end = last.span.end as usize;
                let after = &f.text[end..t];
                let comma = after.find(|c: char| !c.is_whitespace()).filter(|&k| after[k..].starts_with(','));
                match (comma, multi) {
                    (Some(k), true) => Prim { start: end + k + 1, end: end + k + 1, new: format!("\n{}{arm},", indent_of(last.span.start as usize)) },
                    (Some(k), false) => Prim { start: end + k + 1, end: end + k + 1, new: format!(" {arm},") },
                    (None, true) => Prim { start: end, end, new: format!(",\n{}{arm},", indent_of(last.span.start as usize)) },
                    (None, false) => Prim { start: end, end, new: format!(", {arm}") },
                }
            }
        };
        files.add(&path, prim)?;
        written.todos += 1;

        // A bare arm in another module needs the variant in its import.
        let here = module_of.get(&path).cloned().unwrap_or_default();
        if prefix.is_empty() && here != ask.module && import_added.insert(path.clone()) {
            let import = ast.items.iter().find_map(|d| match d {
                glyph_ast::Decl::Import(imp) if module_segments(&imp.path) == ask.module => match &imp.kind {
                    glyph_ast::ImportKind::Named(names) => Some((imp.span, names.iter().any(|n| n.as_ref() == variant))),
                    _ => None,
                },
                _ => None,
            });
            match import {
                Some((_, true)) => {}
                Some((span, false)) => {
                    let f = files.open(&path)?;
                    let itext = &f.text[span.start as usize..span.end as usize];
                    let Some(close) = itext.rfind('}') else { continue };
                    let before = itext[..close].trim_end();
                    let at = span.start as usize + before.len();
                    let text = match before.ends_with(',') {
                        true => format!(" {variant},"),
                        false => format!(", {variant}"),
                    };
                    files.add(&path, Prim { start: at, end: at, new: text })?;
                    written.imports.push((
                        path.clone(),
                        (span.start as usize, span.end as usize),
                        format!("the arm written in `{here}` names `{variant}` bare, so `{here}`'s import of `{}` names it too", ask.module),
                    ));
                }
                None => refused.push(Refusal {
                    reason: format!(
                        "this match names the variants bare and `{here}` imports none of them from `{}` by \
                         name, so the arm's name would not resolve",
                        ask.module
                    ),
                    sites: vec![site(&path, &e["range"])],
                }),
            }
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The fixture `check_exact_or_absent.py` reads as `refactor-plan`.
    const PAY: &str = include_str!("../../../../../tests/exact-or-absent/refactor-sites/src/pay.glyph");
    const VIEW: &str = include_str!("../../../../../tests/exact-or-absent/refactor-sites/src/view.glyph");
    const REPORT: &str = include_str!("../../../../../tests/exact-or-absent/refactor-sites/src/report.glyph");
    const WIRE: &str = include_str!("../../../../../tests/exact-or-absent/refactor-sites/src/wire.glyph");
    /// And `plan-sites`, whose `@example` holds a `match`.
    const STATUS: &str = include_str!("../../../../../tests/exact-or-absent/plan-sites/src/status.glyph");
    /// `implementation-sites`, for `add_member`.
    const IMPL_PAY: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/pay.glyph");
    const IMPL_SHOP: &str = include_str!("../../../../../tests/exact-or-absent/implementation-sites/src/shop.glyph");
    /// `signature-sites`, for `change_signature`.
    const CALC: &str = include_str!("../../../../../tests/exact-or-absent/signature-sites/src/calc.glyph");
    const APP: &str = include_str!("../../../../../tests/exact-or-absent/signature-sites/src/app.glyph");

    fn project(files: &[(&str, &str)]) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "glyph_refactor_{}_{}",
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

    fn sites() -> PathBuf {
        project(&[("pay.glyph", PAY), ("view.glyph", VIEW), ("report.glyph", REPORT), ("wire.glyph", WIRE)])
    }

    fn implementation_sites() -> PathBuf {
        project(&[("pay.glyph", IMPL_PAY), ("shop.glyph", IMPL_SHOP)])
    }

    fn signature_sites() -> PathBuf {
        project(&[("calc.glyph", CALC), ("app.glyph", APP)])
    }

    fn ask(server: &mut Server, tool: &str, args: Value) -> Value {
        let text = call_tool(&json!({ "name": tool, "arguments": args }), server).unwrap_or_else(|e| panic!("{tool} refused: {e}"));
        serde_json::from_str(&text).unwrap()
    }

    type Site = (String, String);

    fn key(v: &Value) -> Site {
        (str_of(v, "path"), v["range"].to_string())
    }

    /// The plan entry an edit fulfils, by its own site.
    fn entry_key(e: &Value) -> Site {
        (str_of(&e["plan_entry"], "path"), e["plan_entry"]["range"].to_string())
    }

    /// The agreement: one edit per plan entry, at its path and range, and
    /// nothing else but import lines that say why.
    fn agrees(server: &mut Server, args: Value) -> Value {
        let answer = ask(server, "glyph_refactor", args.clone());
        let plan = ask(server, "glyph_plan", answer["plan"]["arguments"].clone());
        let entries: Vec<Site> = plan["plan"].as_array().unwrap().iter().map(key).collect();
        let edits = answer["edits"].as_array().unwrap();
        let from_plan: Vec<Site> = edits.iter().filter(|e| !e["plan_entry"].is_null()).map(entry_key).collect();
        // An edit is made at its entry's range, or across the list after it.
        for e in edits.iter().filter(|e| !e["plan_entry"].is_null()) {
            assert_eq!(e["path"], e["plan_entry"]["path"], "{e}");
            let start = |r: &Value| (r["start"]["line"].as_u64().unwrap(), r["start"]["character"].as_u64().unwrap());
            assert_eq!(start(&e["range"]), start(&e["plan_entry"]["range"]), "{e}");
        }
        assert_eq!(
            from_plan.iter().collect::<BTreeSet<_>>(),
            entries.iter().collect::<BTreeSet<_>>(),
            "{args}: the edits are not the plan's entries: {answer}"
        );
        assert_eq!(from_plan.len(), entries.len(), "{args}: an entry has two edits: {answer}");
        for e in edits.iter().filter(|e| e["plan_entry"].is_null()) {
            assert!(e["reason"].is_string(), "{e}");
            assert!(str_of(e, "old").starts_with("import "), "an edit beyond the plan that is not an import: {e}");
        }
        answer
    }

    /// The patched text of `path`, read off the edits the way `glyph
    /// refactor` applies them: the outermost edits, each holding the rest.
    fn patched(root: &Path, answer: &Value, path: &str) -> String {
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        let index = LineIndex::new(&text);
        let off = |p: &Value| index.offset(&text, p["line"].as_u64().unwrap() as u32, p["character"].as_u64().unwrap() as u32);
        let mut edits: Vec<(usize, usize, String)> = answer["edits"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["path"] == path)
            .map(|e| (off(&e["range"]["start"]), off(&e["range"]["end"]), str_of(e, "new")))
            .collect();
        edits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut out = String::new();
        let mut at = 0;
        for (s, e, new) in edits {
            if s < at {
                continue;
            }
            out.push_str(&text[at..s]);
            out.push_str(&new);
            at = e;
        }
        out.push_str(&text[at..]);
        out
    }

    fn write_patch(root: &Path, answer: &Value) {
        let paths: Vec<String> = answer["files"].as_array().unwrap().iter().map(|f| str_of(f, "path")).collect();
        let texts: Vec<(String, String)> = paths.iter().map(|p| (p.clone(), patched(root, answer, p))).collect();
        for (p, t) in texts {
            std::fs::write(root.join(&p), t).unwrap();
        }
    }

    fn reasons(answer: &Value) -> Vec<String> {
        answer["refused"].as_array().unwrap().iter().map(|r| str_of(r, "reason")).collect()
    }

    /// Each diagnostic the verify answer carries, as `(path, code)`.
    fn codes(verify: &Value) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for f in verify["files"].as_array().into_iter().flatten() {
            for d in f["diagnostics"].as_array().into_iter().flatten() {
                out.push((str_of(f, "path"), str_of(d, "code")));
            }
        }
        out
    }

    #[test]
    fn a_function_rename_writes_the_plan_and_nothing_that_shares_the_spelling() {
        let root = sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "amount_owed" }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        assert_eq!(a["verify"]["summary"]["clean"], true, "{a}");
        let pay = patched(&root, &a, "src/pay.glyph");
        let view = patched(&root, &a, "src/view.glyph");
        let report = patched(&root, &a, "src/report.glyph");
        // The declaration, the `@example`, the import, a call, a qualified call.
        assert!(pay.contains("pub fn amount_owed(p: Payment)") && pay.contains("@example amount_owed(Pending) == 0"), "{pay}");
        assert!(view.contains("receipt }") || view.contains("amount_owed, receipt"), "{view}");
        assert!(view.contains("return amount_owed(p)"), "{view}");
        assert!(report.contains("pay.amount_owed(p) + total_due()"), "{report}");
        // A comment, a string and another module's `total_due` are untouched.
        assert!(pay.contains("// total_due reads Pending as nothing owed."), "{pay}");
        assert!(view.contains("return \"total_due\""), "{view}");
        assert!(report.contains("pub fn total_due() -> int"), "{report}");
        // The patch is a unified diff per changed file, with content hashes.
        assert_eq!(a["patch"].as_array().unwrap().len(), 3, "{a}");
        assert!(str_of(&a["patch"][0], "diff").starts_with("--- a/src/pay.glyph\n+++ b/src/pay.glyph\n@@ "), "{a}");
        for f in a["files"].as_array().unwrap() {
            let p = str_of(f, "path");
            assert_eq!(str_of(f, "hash"), content_hash(&std::fs::read_to_string(root.join(&p)).unwrap()));
            assert_eq!(str_of(f, "new_hash"), content_hash(&patched(&root, &a, &p)));
        }
        // The answer ends with the `glyph_verify` call for the files it writes.
        let written: Vec<String> = a["files"].as_array().unwrap().iter().map(|f| str_of(f, "path")).collect();
        assert_eq!(a["next"]["tool"], "glyph_verify", "{a}");
        assert_eq!(a["next"]["arguments"], json!({ "paths": written }), "{a}");
        assert!(str_of(&a["next"], "command").starts_with("glyph query verify --path src/"), "{a}");
    }

    /// After the rename the tree reports what it reported before, and the
    /// verify held in memory is the one a real write gives.
    #[test]
    fn each_rename_kind_agrees_and_verifies_like_a_write() {
        for (entity, new) in [
            ("pay::Pending", "Waiting"),
            ("pay::Payment", "Charge"),
            ("pay::LIMIT", "CAP"),
            ("pay::Receipt.amount", "total"),
            ("pay::receipt", "make_receipt"),
        ] {
            let root = sites();
            let mut server = Server::new(root.clone());
            let a = agrees(&mut server, json!({ "kind": "rename", "entity": entity, "new_name": new }));
            assert_eq!(a["summary"]["applies"], true, "{entity}: {a}");
            let paths: Vec<String> = a["files"].as_array().unwrap().iter().map(|f| str_of(f, "path")).collect();
            let before = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
            assert_eq!(codes(&a["verify"]), codes(&before), "{entity}: {a}");
            write_patch(&root, &a);
            let after = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
            assert_eq!(a["verify"], after, "{entity}: the verify in memory is not the verify after a write");
        }
    }

    #[test]
    fn add_variant_writes_one_todo_arm_per_match_and_the_import_it_needs() {
        let root = sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "add_variant", "entity": "pay::Payment", "variant": "Refunded", "payload": "Receipt" }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        let verify = &a["verify"];
        let found = codes(verify);
        assert_eq!(found.len(), 5, "{a}");
        assert!(found.iter().all(|(_, c)| c == "E0273"), "{a}");
        for f in verify["files"].as_array().unwrap() {
            for d in f["diagnostics"].as_array().unwrap() {
                assert_eq!(d["next"]["tool"], "glyph_symbol", "{d}");
                assert_eq!(d["next"]["arguments"]["entity"], "pay::Receipt", "{d}");
            }
        }
        let pay = patched(&root, &a, "src/pay.glyph");
        assert!(pay.contains("  | Failed(string)\n  | Refunded(Receipt)\n"), "{pay}");
        // The absorbing match gets its arm before the `else`.
        assert!(pay.contains("    Refunded(_) => todo(\"write the Refunded arm\"),\n    else => false,"), "{pay}");
        // Qualified arms stay qualified; bare arms in another module import it.
        assert!(patched(&root, &a, "src/report.glyph").contains("    pay.Refunded(_) => todo("), "{a}");
        let view = patched(&root, &a, "src/view.glyph");
        assert!(view.contains("import pay { Payment, Pending, Paid, Failed, total_due, receipt, Refunded }"), "{view}");
        let imports: Vec<&Value> = a["edits"].as_array().unwrap().iter().filter(|e| e["plan_entry"].is_null()).collect();
        assert_eq!(imports.len(), 1, "{a}");
        // The verify held in memory is the one a real write gives, and
        // replacing every `todo` with a value leaves the tree clean.
        let paths: Vec<String> = a["files"].as_array().unwrap().iter().map(|f| str_of(f, "path")).collect();
        write_patch(&root, &a);
        assert_eq!(a["verify"], ask(&mut server, "glyph_verify", json!({ "paths": paths })));
        let fill = |p: &str, values: &[&str]| {
            let mut text = std::fs::read_to_string(root.join(p)).unwrap();
            for v in values {
                text = text.replacen("todo(\"write the Refunded arm\")", v, 1);
            }
            std::fs::write(root.join(p), text).unwrap();
        };
        fill("src/pay.glyph", &["\"refunded\"", "true", "0"]);
        fill("src/report.glyph", &["4"]);
        fill("src/view.glyph", &["\"<\""]);
        let clean = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
        assert_eq!(clean["summary"]["clean"], true, "{clean}");
        assert_eq!(clean["summary"]["errors"], 0, "{clean}");
    }

    #[test]
    fn leave_absorbing_skips_the_catch_all_match_and_lists_it() {
        let mut server = Server::new(sites());
        let a = agrees(&mut server, json!({ "kind": "add_variant", "entity": "pay::Payment", "variant": "Voided", "leave_absorbing": true }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        assert_eq!(codes(&a["verify"]).len(), 4, "{a}");
        let review = a["review"].as_array().unwrap();
        assert_eq!(review.len(), 1, "{a}");
        assert_eq!(review[0]["enclosing"], "pay::is_settled", "{a}");
    }

    /// The match inside an `@example` is no plan entry, so nothing is written
    /// there; the answer names it (G858's class) instead.
    #[test]
    fn a_match_in_an_example_is_listed_as_not_written() {
        let mut server = Server::new(project(&[("status.glyph", STATUS)]));
        let a = agrees(&mut server, json!({ "kind": "add_variant", "entity": "status::Status", "variant": "Refunded" }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        let nw = a["not_written"].as_array().unwrap();
        assert_eq!(nw.len(), 1, "{a}");
        assert_eq!(nw[0]["declaration"], "status::first", "{a}");
    }

    #[test]
    fn a_field_or_variant_that_crosses_a_boundary_is_refused_unless_allowed() {
        let mut server = Server::new(sites());
        for entity in ["wire::Order.id", "wire::Open"] {
            let new = if entity.ends_with(".id") { "key" } else { "Opened" };
            let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": entity, "new_name": new }));
            assert_eq!(a["summary"]["applies"], false, "{a}");
            let wire = &a["refused"][0];
            assert!(str_of(wire, "reason").starts_with("wire change:"), "{a}");
            assert_eq!(wire["sites"][0]["checks"], "wire::Order", "{a}");
            let allowed = agrees(&mut server, json!({ "kind": "rename", "entity": entity, "new_name": new, "allow_wire_change": true }));
            assert_eq!(allowed["summary"]["applies"], true, "{allowed}");
            assert!(str_of(&allowed["wire_change"], "consequence").contains("will no longer parse"), "{allowed}");
        }
    }

    #[test]
    fn a_collision_is_refused_at_its_site() {
        let mut server = Server::new(sites());
        // The declaring module already declares the name.
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::LIMIT", "new_name": "receipt" }));
        assert!(reasons(&a).iter().any(|r| r.starts_with("collision: `pay` already declares `receipt`")), "{a}");
        // A module that imports it by name declares the name.
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "owed" }));
        assert!(reasons(&a).iter().any(|r| r.starts_with("collision: `view` imports `total_due` by name")), "{a}");
        // A local binding at a reference site.
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::receipt", "new_name": "id" }));
        let local: Vec<String> = reasons(&a).into_iter().filter(|r| r.contains("already writes a name `id`")).collect();
        assert_eq!(local.len(), 1, "{a}");
        assert!(local[0].contains("view::txn"), "{a}");
        // A field the record already declares.
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::Receipt.amount", "new_name": "transaction_id" }));
        assert!(reasons(&a).iter().any(|r| r.contains("already declares a field `transaction_id`")), "{a}");
    }

    #[test]
    fn an_invalid_name_is_refused() {
        let mut server = Server::new(sites());
        for (args, want) in [
            (json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "TotalDue" }), "is not snake_case"),
            (json!({ "kind": "rename", "entity": "pay::Pending", "new_name": "waiting" }), "is not PascalCase"),
            (json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "match" }), "is a reserved word"),
            (json!({ "kind": "rename", "entity": "pay::Pending", "new_name": "Some" }), "is a prelude name"),
            (json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "1x" }), "is not a Glyph identifier"),
            (json!({ "kind": "add_variant", "entity": "pay::Payment", "variant": "refunded" }), "is not PascalCase"),
            (json!({ "kind": "add_variant", "entity": "pay::Payment", "variant": "Paid" }), "is already a variant"),
        ] {
            let a = ask(&mut server, "glyph_refactor", args.clone());
            assert_eq!(a["summary"]["applies"], false, "{args}: {a}");
            assert!(reasons(&a)[0].contains(want), "{args}: {a}");
            assert!(a["edits"].as_array().unwrap().is_empty(), "{a}");
        }
    }

    #[test]
    fn an_entity_glyph_does_not_own_and_a_module_are_refused() {
        let mut server = Server::new(sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "std/json::parse", "new_name": "decode" }));
        assert!(reasons(&a)[0].starts_with("not owned:"), "{a}");
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "add_variant", "entity": "std/option::Option", "variant": "Maybe" }));
        assert!(reasons(&a)[0].starts_with("not owned:"), "{a}");
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay", "new_name": "billing" }));
        assert!(reasons(&a)[0].starts_with("module:"), "{a}");
    }

    #[test]
    fn an_unindexed_file_is_refused() {
        let root = project(&[("pay.glyph", PAY), ("view.glyph", VIEW), ("broken.glyph", "module broken\npub fn f( -> int {\n")]);
        let mut server = Server::new(root);
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "amount_owed" }));
        assert!(reasons(&a)[0].starts_with("incomplete index:"), "{a}");
        assert_eq!(a["refused"][0]["sites"][0]["path"], "src/broken.glyph", "{a}");
    }

    #[test]
    fn a_pattern_that_destructures_the_field_is_refused_at_its_site() {
        let mut server = Server::new(sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "rename", "entity": "pay::Receipt.transaction_id", "new_name": "txn" }));
        assert_eq!(a["summary"]["applies"], false, "{a}");
        let r = a["refused"].as_array().unwrap().iter().find(|r| str_of(r, "reason").starts_with("a pattern destructures")).expect("the pattern refusal");
        assert_eq!(r["sites"][0]["path"], "src/pay.glyph", "{a}");
        assert_eq!(r["sites"][0]["range"]["start"]["line"], 15, "{a}");
    }

    #[test]
    fn a_payload_that_does_not_resolve_is_refused() {
        let mut server = Server::new(sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "add_variant", "entity": "pay::Payment", "variant": "Lost", "payload": "Nope" }));
        assert_eq!(a["summary"]["applies"], false, "{a}");
        assert!(reasons(&a).iter().any(|r| r.starts_with("the payload type does not resolve")), "{a}");
    }

    #[test]
    fn an_argument_the_kind_does_not_take_is_refused() {
        let mut server = Server::new(sites());
        let mut err = |args: Value| call_tool(&json!({ "name": "glyph_refactor", "arguments": args }), &mut server).expect_err("refused");
        assert!(err(json!({ "kind": "rename", "entity": "pay::total_due" })).contains("needs `new_name`"));
        assert!(err(json!({ "kind": "rename", "entity": "pay::total_due", "new_name": "x", "variant": "V" })).contains("does not take `variant`"));
        assert!(err(json!({ "kind": "remove", "entity": "pay::total_due" })).contains("not a kind"));
    }

    /// A variant written as a field of its union is refused with the form
    /// that addresses it.
    #[test]
    fn a_variant_written_as_a_field_is_refused_with_its_own_form() {
        let mut server = Server::new(sites());
        let err = call_tool(&json!({ "name": "glyph_refactor", "arguments": { "kind": "rename", "entity": "pay::Payment.Pending", "new_name": "Waiting" } }), &mut server).expect_err("refused");
        assert!(err.contains("a variant is addressed as `pay::Pending`"), "{err}");
        let err = call_tool(&json!({ "name": "glyph_refactor", "arguments": { "kind": "rename", "entity": "pay::Payment.nope", "new_name": "x" } }), &mut server).expect_err("refused");
        assert!(err.contains("which has none"), "{err}");
    }


    // ========================================================================
    // add_member
    // ========================================================================

    /// Replace every `todo("...")` in the written files, in order, with the
    /// values given for each file.
    fn fill(root: &Path, file: &str, call: &str, values: &[&str]) {
        let mut text = std::fs::read_to_string(root.join(file)).unwrap();
        for v in values {
            assert!(text.contains(call), "{file} holds no {call}");
            text = text.replacen(call, v, 1);
        }
        assert!(!text.contains(call), "{file} still holds {call}");
        std::fs::write(root.join(file), text).unwrap();
    }

    fn paths_of(answer: &Value) -> Vec<String> {
        answer["files"].as_array().unwrap().iter().map(|f| str_of(f, "path")).collect()
    }

    #[test]
    fn a_required_member_writes_one_todo_per_implementation_after_any_spread() {
        let root = implementation_sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "fn(string) -> bool" }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        // One E0273 per written field and nothing else.
        let found = codes(&a["verify"]);
        assert_eq!(found.len(), 5, "{a}");
        assert!(found.iter().all(|(_, c)| c == "E0273"), "{a}");
        let pay = patched(&root, &a, "src/pay.glyph");
        assert!(pay.contains("  cancel: fn(string) -> bool,\n  refund: fn(string) -> bool,\n}"), "{pay}");
        // The spread literal gets the field after the spread.
        assert!(pay.contains("    ...card,\n    charge: charge_card,\n    cancel: fn(id: string) -> bool { false },\n    refund: todo(\"supply refund\"),\n  }"), "{pay}");
        // A literal only the shape fits is no implementation and gets nothing.
        assert!(pay.contains("  let _loose = {\n    charge: charge_card,\n    cancel: cancel_card,\n  }"), "{pay}");
        // The values passed on are listed, and get no edit.
        let forwarded = a["forwarded"].as_array().unwrap();
        assert_eq!(forwarded.len(), 3, "{a}");
        assert!(pay.contains("refund(card, \"id\")") && pay.contains("  run(card, amount)"), "{pay}");
        // The verify held in memory is the one a real write gives, and
        // filling every `todo` leaves the tree clean.
        let paths = paths_of(&a);
        write_patch(&root, &a);
        assert_eq!(a["verify"], ask(&mut server, "glyph_verify", json!({ "paths": paths })));
        let lambda = "fn(id: string) -> bool { true }";
        fill(&root, "src/pay.glyph", "todo(\"supply refund\")", &[lambda, lambda, lambda, lambda]);
        fill(&root, "src/shop.glyph", "todo(\"supply refund\")", &[lambda]);
        let clean = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
        assert_eq!(clean["summary"]["clean"], true, "{clean}");
    }

    #[test]
    fn an_optional_member_changes_only_the_declaration_and_lists_each_implementation() {
        let root = implementation_sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "add_member", "entity": "pay::Processor", "field": "refund", "type": "fn(string) -> bool", "optional": true }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        assert_eq!(paths_of(&a), ["src/pay.glyph"], "{a}");
        let changed: Vec<&Value> = a["edits"].as_array().unwrap().iter().filter(|e| e.get("unchanged").is_none()).collect();
        assert_eq!(changed.len(), 1, "{a}");
        assert!(str_of(changed[0], "new").contains("refund?: fn(string) -> bool,"), "{a}");
        assert_eq!(a["review"].as_array().unwrap().len(), 5, "{a}");
        // The original diagnostics, unchanged.
        let before = ask(&mut server, "glyph_verify", json!({ "paths": paths_of(&a) }));
        assert_eq!(codes(&a["verify"]), codes(&before), "{a}");
        write_patch(&root, &a);
        assert_eq!(a["verify"], ask(&mut server, "glyph_verify", json!({ "paths": paths_of(&a) })));
    }

    #[test]
    fn a_required_member_on_a_type_that_crosses_a_boundary_is_refused_unless_allowed() {
        let mut server = Server::new(sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "add_member", "entity": "wire::Order", "field": "note", "type": "string" }));
        assert_eq!(a["summary"]["applies"], false, "{a}");
        assert!(reasons(&a)[0].starts_with("wire change:"), "{a}");
        assert_eq!(a["refused"][0]["sites"][0]["checks"], "wire::Order", "{a}");
        let allowed = agrees(&mut server, json!({ "kind": "add_member", "entity": "wire::Order", "field": "note", "type": "string", "allow_wire_change": true }));
        assert_eq!(allowed["summary"]["applies"], true, "{allowed}");
        assert!(str_of(&allowed["wire_change"], "consequence").contains("will no longer parse"), "{allowed}");
        let optional = agrees(&mut server, json!({ "kind": "add_member", "entity": "wire::Order", "field": "note", "type": "string", "optional": true }));
        assert_eq!(optional["summary"]["applies"], true, "{optional}");
        assert!(optional.get("wire_change").is_none(), "{optional}");
    }

    #[test]
    fn add_member_refuses_what_it_cannot_add() {
        let mut server = Server::new(implementation_sites());
        for (args, want) in [
            (json!({ "kind": "add_member", "entity": "pay::Handler", "field": "x", "type": "int" }), "not a record:"),
            (json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "cancel", "type": "int" }), "collision: `pay::PaymentProcessor` already declares a field `cancel`"),
            (json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "Refund", "type": "int" }), "is not snake_case"),
            (json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "match", "type": "int" }), "is a reserved word"),
            (json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "Nope" }), "the field's type does not resolve"),
            (json!({ "kind": "add_member", "entity": "std/json::parse", "field": "x", "type": "int" }), "not owned:"),
        ] {
            let a = ask(&mut server, "glyph_refactor", args.clone());
            assert_eq!(a["summary"]["applies"], false, "{args}: {a}");
            assert!(reasons(&a).iter().any(|r| r.contains(want)), "{args}: {a}");
        }
        let root = project(&[("pay.glyph", IMPL_PAY), ("shop.glyph", IMPL_SHOP), ("broken.glyph", "module broken\npub fn f( -> int {\n")]);
        let mut server = Server::new(root);
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "int" }));
        assert!(reasons(&a)[0].starts_with("incomplete index:"), "{a}");
        let mut err = |args: Value| call_tool(&json!({ "name": "glyph_refactor", "arguments": args }), &mut server).expect_err("refused");
        assert!(err(json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund" })).contains("needs `type`"));
        assert!(err(json!({ "kind": "add_member", "entity": "pay::PaymentProcessor.cancel", "field": "refund", "type": "int" })).contains("not of `module::Record.field`"));
        assert!(err(json!({ "kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "int", "variant": "V" })).contains("does not take `variant`"));
    }

    // ========================================================================
    // change_signature
    // ========================================================================

    #[test]
    fn an_added_parameter_writes_one_todo_per_call_tests_included() {
        let root = signature_sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "factor:int", "at": 3 }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        let calc = patched(&root, &a, "src/calc.glyph");
        let app = patched(&root, &a, "src/app.glyph");
        // The declaration, the `@example`, a nested call, a call through a
        // `let` and one through a `const`, a named and a qualified call.
        assert!(calc.contains("pub fn total(a: int, b: int, factor: int) -> int"), "{calc}");
        assert!(calc.contains("@example total(2, 3, todo(\"pass factor\")) == 5"), "{calc}");
        assert!(calc.contains("total(total(n, 1, todo(\"pass factor\")), n, todo(\"pass factor\"))"), "{calc}");
        assert!(calc.contains("return t(n, 1, todo(\"pass factor\"))"), "{calc}");
        assert!(calc.contains("return SUM(n, 2, todo(\"pass factor\"))"), "{calc}");
        assert!(app.contains("total(n, 4, todo(\"pass factor\")) + calc.total(1, n, todo(\"pass factor\"))"), "{app}");
        // A binding read and the imports are entries with nothing to write.
        let unchanged = a["edits"].as_array().unwrap().iter().filter(|e| e.get("unchanged").is_some()).count();
        assert_eq!(unchanged, 3, "{a}");
        // One E0273 per argument `glyph_verify` checks, and nothing else; the
        // `@example` call is listed apart, because verify runs no tests.
        let found = codes(&a["verify"]);
        assert_eq!(found.len(), 7, "{a}");
        assert!(found.iter().all(|(_, c)| c == "E0273"), "{a}");
        let tests = a["in_tests"].as_array().unwrap();
        assert_eq!(tests.len(), 1, "{a}");
        assert_eq!(tests[0]["context"], "example", "{a}");
        let paths = paths_of(&a);
        write_patch(&root, &a);
        assert_eq!(a["verify"], ask(&mut server, "glyph_verify", json!({ "paths": paths })));
        fill(&root, "src/calc.glyph", "todo(\"pass factor\")", &["0", "0", "0", "0", "0", "0"]);
        fill(&root, "src/app.glyph", "todo(\"pass factor\")", &["0", "0"]);
        let clean = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
        assert_eq!(clean["summary"]["clean"], true, "{clean}");
    }

    /// No change_signature edit ends past the closing paren of the call's
    /// arguments, or the declaration's parameters, that its plan entry heads;
    /// and a wider edit could not pass the same check.
    #[test]
    fn each_signature_edit_ends_at_the_list_its_entry_heads() {
        for args in [
            json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "factor:int", "at": 3 }),
            json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "first:int", "at": 1 }),
            json!({ "kind": "change_signature", "entity": "calc::scale", "remove_param": 2 }),
        ] {
            let root = signature_sites();
            let mut server = Server::new(root.clone());
            let a = agrees(&mut server, args.clone());
            let mut widened = 0;
            for e in a["edits"].as_array().unwrap().iter().filter(|e| e.get("unchanged").is_none()) {
                let text = std::fs::read_to_string(root.join(str_of(e, "path"))).unwrap();
                let index = LineIndex::new(&text);
                let off = |p: &Value| index.offset(&text, p["line"].as_u64().unwrap() as u32, p["character"].as_u64().unwrap() as u32);
                let anchor_end = off(&e["plan_entry"]["range"]["end"]);
                let end = off(&e["range"]["end"]);
                assert!(signature::ends_at_its_list(&text, anchor_end, end), "{args}: {e}");
                assert!(str_of(e, "old").ends_with(')'), "{args}: {e}");
                assert!(!signature::ends_at_its_list(&text, anchor_end, end + 1), "{args}: {e}");
                widened += 1;
            }
            assert!(widened >= 5, "{args}: {a}");
            assert_eq!(a["summary"]["applies"], true, "{args}: {a}");
        }
        let a = ask(&mut Server::new(signature_sites()), "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "factor:int", "at": 3 }));
        let lines: Vec<String> = a["summary"]["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
        assert!(lines.contains(&"8 `todo` arguments to fill".to_string()), "{lines:?}");
        assert!(lines.contains(&"1 `todo` in `@example` code, reported by `glyph check` and not by `verify`".to_string()), "{lines:?}");
    }

    #[test]
    fn a_removed_parameter_deletes_each_argument_and_keeps_the_diagnostics() {
        let root = signature_sites();
        let mut server = Server::new(root.clone());
        let a = agrees(&mut server, json!({ "kind": "change_signature", "entity": "calc::scale", "remove_param": 2 }));
        assert_eq!(a["summary"]["applies"], true, "{a}");
        let calc = patched(&root, &a, "src/calc.glyph");
        assert!(calc.contains("@example scale(4) == 8\npub fn scale(n: int) -> int"), "{calc}");
        assert!(calc.contains("return scale(c.step) + scale(1)"), "{calc}");
        assert!(patched(&root, &a, "src/app.glyph").contains("+ scale(n)\n"), "{a}");
        let paths = paths_of(&a);
        let before = ask(&mut server, "glyph_verify", json!({ "paths": paths }));
        assert_eq!(codes(&a["verify"]), codes(&before), "{a}");
        write_patch(&root, &a);
        assert_eq!(a["verify"], ask(&mut server, "glyph_verify", json!({ "paths": paths })));
    }

    #[test]
    fn a_used_parameter_and_an_argument_with_effects_are_refused() {
        let mut server = Server::new(signature_sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::total", "remove_param": 2 }));
        assert!(reasons(&a)[0].starts_with("parameter used:"), "{a}");
        assert_eq!(a["refused"][0]["sites"][0]["range"]["start"]["line"], 14, "{a}");
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::pad", "remove_param": 2 }));
        assert_eq!(a["summary"]["applies"], false, "{a}");
        assert_eq!(reasons(&a).len(), 1, "{a}");
        assert!(reasons(&a)[0].starts_with("an argument with effects: `total(n, 1)`"), "{a}");
        let dropped = agrees(&mut server, json!({ "kind": "change_signature", "entity": "calc::pad", "remove_param": 2, "drop_effects": true }));
        assert_eq!(dropped["summary"]["applies"], true, "{dropped}");
        let d = dropped["dropped_effects"].as_array().unwrap();
        assert_eq!(d.len(), 1, "{dropped}");
        assert_eq!(d[0]["argument"], "total(n, 1)", "{dropped}");
    }

    #[test]
    fn a_function_whose_signature_a_slot_fixes_is_refused_at_the_slot() {
        let mut server = Server::new(signature_sites());
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::double", "add_param": "x:int", "at": 2 }));
        assert_eq!(a["summary"]["applies"], false, "{a}");
        let r = reasons(&a);
        assert_eq!(r.len(), 2, "{a}");
        assert!(r.iter().any(|x| x.starts_with("function-typed slot:") && x.contains("a field slot")), "{a}");
        assert!(r.iter().any(|x| x.starts_with("through a field:") && x.contains("`calc::Pricer.price`")), "{a}");
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::half", "add_param": "x:int", "at": 2 }));
        assert!(reasons(&a).iter().any(|x| x.starts_with("function-typed slot:") && x.contains("const annotation")), "{a}");
        let slot = &a["refused"][0]["sites"][0]["slot"];
        assert_eq!(slot["type"], "fn(int) -> int", "{a}");
    }

    #[test]
    fn change_signature_refuses_what_is_not_mechanical_or_not_its_own() {
        let mut server = Server::new(signature_sites());
        for key in ["param_type", "return_type", "reorder"] {
            let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::total", key: "x" }));
            assert!(reasons(&a)[0].starts_with("not a mechanical edit: "), "{a}");
            assert!(reasons(&a)[0].contains("glyph_plan"), "{a}");
        }
        for (args, want) in [
            (json!({ "kind": "change_signature", "entity": "calc::Config", "add_param": "x:int", "at": 1 }), "not a function:"),
            (json!({ "kind": "change_signature", "entity": "std/json::parse", "add_param": "x:int", "at": 1 }), "not owned:"),
            (json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "X:int", "at": 1 }), "is not snake_case, as a parameter is"),
            (json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "a:int", "at": 1 }), "collision: `calc::total` already has a parameter `a`"),
            (json!({ "kind": "change_signature", "entity": "calc::through_let", "add_param": "t:int", "at": 1 }), "collision: the body of `calc::through_let` already writes a name `t`"),
            (json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "x:Nope", "at": 1 }), "the parameter's type does not resolve"),
            (json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "x:int", "at": 4 }), "no position 4"),
            (json!({ "kind": "change_signature", "entity": "calc::total", "remove_param": 3 }), "no parameter 3"),
        ] {
            let a = ask(&mut server, "glyph_refactor", args.clone());
            assert_eq!(a["summary"]["applies"], false, "{args}: {a}");
            assert!(reasons(&a).iter().any(|r| r.contains(want)), "{args}: {a}");
        }
        let root = project(&[("calc.glyph", CALC), ("app.glyph", APP), ("broken.glyph", "module broken\npub fn f( -> int {\n")]);
        let mut server = Server::new(root);
        let a = ask(&mut server, "glyph_refactor", json!({ "kind": "change_signature", "entity": "calc::scale", "remove_param": 2 }));
        assert!(reasons(&a)[0].starts_with("incomplete index:"), "{a}");
        let mut err = |args: Value| call_tool(&json!({ "name": "glyph_refactor", "arguments": args }), &mut server).expect_err("refused");
        assert!(err(json!({ "kind": "change_signature", "entity": "calc::total" })).contains("takes one of"));
        assert!(err(json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "x:int" })).contains("needs `at`"));
        assert!(err(json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "x", "at": 1 })).contains("`name:type`"));
        assert!(err(json!({ "kind": "change_signature", "entity": "calc::total", "remove_param": 0 })).contains("counted from 1"));
        assert!(err(json!({ "kind": "change_signature", "entity": "calc::total", "add_param": "x:int", "at": 1, "drop_effects": true })).contains("goes with `remove_param`"));
    }
}
