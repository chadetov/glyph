//! `add_member`: a new field on a record, and what every implementation
//! writes for it.
//!
//! The declaration gets `f: T` (or `f?: T`). For a required field, every
//! record literal `glyph_plan` lists gets `f: todo("supply f")` as its last
//! key, which puts it after any spread: a key after a spread wins, so the
//! literal supplies the field whatever the spread holds. A value passed on
//! (`forwarded`) is no plan entry and gets no edit; it carries the field once
//! its own construction is written. For an optional field the literals keep
//! compiling and are listed under `review`.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn write_add_member(
    ask: &Ask,
    record: &(String, String),
    server: &mut Server,
    plan: &Value,
    entries: &[Value],
    files: &mut Files,
    notes: &mut BTreeMap<usize, String>,
    refused: &mut Vec<Refusal>,
    review: &mut Vec<Value>,
) -> Result<Written, String> {
    let field = ask.target.as_str();
    let ty = ask.ty.clone().unwrap_or_default();
    let mut written = Written { type_what: "the field's type", ..Written::default() };
    let root = files.root.clone();
    let mut asts: BTreeMap<String, glyph_ast::Module> = BTreeMap::new();
    {
        let place = files.place.clone();
        let project = server.project(&place.0, &place.1);
        let db = &project.db;
        for (fpath, entry) in project.searched() {
            if let Some(m) = glyph_db::parse_module(db, entry.file).module() {
                asts.insert(display_path(&root, fpath), m.clone());
            }
        }
    }
    let value = format!("{field}: todo(\"supply {field}\")");
    for (i, e) in entries.iter().enumerate() {
        let path = str_of(e, "path");
        let (s, t) = files.offsets(&path, &e["range"])?;
        if e["group"] == "declaration" {
            let Some(ast) = asts.get(&path) else {
                return Err(format!("{path} holds the declaration and does not parse"));
            };
            let span = ast.items.iter().find_map(|d| match d {
                glyph_ast::Decl::Type(td) if td.name.as_ref() == record.1 => match &td.body {
                    glyph_ast::TypeExpr::Record { span, .. } => Some(*span),
                    _ => None,
                },
                _ => None,
            });
            let Some(span) = span else {
                return Err(format!("the declaration of `{}` in {path} is not a record", record.1));
            };
            let f = files.open(&path)?;
            let open = f.text[span.start as usize..].find('{').map(|k| span.start as usize + k);
            let Some(l) = open.and_then(|o| list::read(&f.text, o)) else {
                return Err(format!("the record `{}` in {path} has no field list this refactor can read", record.1));
            };
            let decl = match ask.optional {
                true => format!("{field}?: {ty}"),
                false => format!("{field}: {ty}"),
            };
            let (prim, at) = list::insert(&f.text, &l, l.items.len(), &decl);
            written.type_at = Some((path.clone(), at, at + prim.new.len()));
            files.add(&path, prim)?;
            continue;
        }
        if e["group"] != "implementation" {
            refused.push(Refusal {
                reason: "the plan lists a site that is neither the declaration nor a record literal, which \
                         `add_member` does not write"
                    .to_string(),
                sites: vec![site(&path, &e["range"])],
            });
            continue;
        }
        if ask.optional {
            notes.insert(i, format!("compiles without `{field}`, which is optional; listed under `review`"));
            review.push(json!({
                "path": path,
                "range": e["range"],
                "enclosing": e["enclosing"],
                "why": format!("compiles without this field; decide whether it should supply `{field}`"),
            }));
            continue;
        }
        let f = files.open(&path)?;
        let l = match f.text.as_bytes().get(s) {
            Some(b'{') => list::read(&f.text, s).filter(|l| l.close + 1 == t),
            _ => None,
        };
        let Some(l) = l else {
            refused.push(Refusal {
                reason: "the plan lists this site as an implementation and it is not a record literal this \
                         refactor can read"
                    .to_string(),
                sites: vec![site(&path, &e["range"])],
            });
            continue;
        };
        let (prim, _) = list::insert(&f.text, &l, l.items.len(), &value);
        files.add(&path, prim)?;
        written.todos += 1;
    }
    let forwarded: Vec<Value> = plan["not_counted"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["class"] == "forwarded")
        .flat_map(|n| n["sites"].as_array().cloned().unwrap_or_default())
        .map(|s| {
            json!({
                "path": s["path"],
                "range": s["range"],
                "enclosing": s.get("enclosing").cloned().unwrap_or(Value::Null),
                "why": "passes on a value that already exists; it carries the field once the literal that built it supplies one, so no edit is written here",
            })
        })
        .collect();
    written.extra.insert("forwarded".to_string(), json!(forwarded));
    Ok(written)
}
