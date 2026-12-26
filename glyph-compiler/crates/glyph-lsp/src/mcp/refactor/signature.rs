//! `change_signature`: add one parameter or remove one, and write every call
//! site `glyph_plan` lists for `change_signature_type` to match.
//!
//! The plan's entries for this change are the declaration's name and each
//! call's callee, so the edit for an entry covers the parameter list or the
//! argument list that follows it; the entry it fulfils is named in
//! `plan_entry`. An added parameter gets `todo("pass name")` at every direct
//! call and every call through a `const` or a `let` no `mut` reassigns
//! (`glyph_calls`' `value` edge), `@example` calls included. A removed
//! parameter's argument is deleted.
//!
//! A function supplied as a member of a record of functions, or where a
//! function type is declared, has its signature fixed by that slot: changing
//! it alone would break the agreement between the slot and its other
//! implementations. Those sites are refused and named.

use super::*;

/// One source the plan ran, as a site's key to what that source said there.
type SourceSites = BTreeMap<(String, String), (String, Value)>;

fn key(path: &str, range: &Value) -> (String, String) {
    (path.to_string(), range.to_string())
}

/// Every site the plan's sources returned, read again with the arguments the
/// plan names, so each entry can be told apart: a `glyph_calls` edge's kind,
/// and a `glyph_impact` reference's slot.
fn source_sites(server: &mut Server, plan: &Value) -> Result<SourceSites, String> {
    let mut out = SourceSites::new();
    for s in plan["sources"].as_array().into_iter().flatten() {
        let query = str_of(s, "query");
        let answer = run(server, &format!("glyph_{query}"), s["arguments"].clone())?;
        let items: Vec<Value> = match query.as_str() {
            "calls" => answer["edges"].as_array().cloned().unwrap_or_default(),
            "impact" => answer["impact"].as_array().cloned().unwrap_or_default(),
            _ => continue,
        };
        for item in items {
            let k = key(&str_of(&item, "path"), &item["range"]);
            // A `glyph_calls` edge says how the call is made; it goes first.
            match out.get(&k) {
                Some((q, _)) if q == "calls" => {}
                _ => {
                    out.insert(k, (query.clone(), item));
                }
            }
        }
    }
    Ok(out)
}

/// Whether `end` is just past the closing paren of the list that follows the
/// anchor ending at `anchor_end`: whitespace and one `<...>` may come first,
/// then `(`, and `end` is where its own `)` closes it. Counted here on its
/// own, apart from `list::read`, so an edit can never reach past the call's
/// arguments or the declaration's parameters that its plan entry heads.
pub(super) fn ends_at_its_list(text: &str, anchor_end: usize, end: usize) -> bool {
    let bytes = text.as_bytes();
    let mut i = anchor_end;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'<') {
        let mut angle = 0i32;
        while i < bytes.len() {
            match bytes[i] {
                b'<' => angle += 1,
                b'>' => angle -= 1,
                _ => {}
            }
            i += 1;
            if angle == 0 {
                break;
            }
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    if bytes.get(i) != Some(&b'(') {
        return false;
    }
    let mut depth = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1 == end;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// Whether evaluating the argument `text` has no effect: it is a literal, a
/// name, a field read, or a nest of those in an array or record literal.
fn free_of_effects(text: &str) -> bool {
    use glyph_lexer::Token as T;
    let Ok(tokens) = glyph_lexer::tokenize(text) else { return false };
    tokens.iter().enumerate().all(|(i, t)| match &t.token {
        T::Identifier(_) | T::Number(_) | T::True | T::False | T::Void => true,
        T::Dot | T::QDot | T::LBracket | T::RBracket | T::LBrace | T::RBrace | T::Comma | T::Colon => true,
        T::Newline | T::Eof => true,
        T::String(s) => !s.contains("${"),
        T::Minus => matches!(tokens.get(i + 1).map(|n| &n.token), Some(T::Number(_))),
        _ => false,
    })
}

/// The identifier tokens in `text` spelled `name` that are not read off
/// another value (`x.name`), as byte ranges of `text`.
fn writes_name(text: &str, name: &str) -> Vec<(usize, usize)> {
    use glyph_lexer::Token as T;
    let Ok(tokens) = glyph_lexer::tokenize(text) else { return Vec::new() };
    tokens
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            matches!(&t.token, T::Identifier(n) if n.as_ref() == name)
                && !matches!(i.checked_sub(1).map(|j| &tokens[j].token), Some(T::Dot | T::QDot))
        })
        .map(|(_, t)| (t.span.start as usize, t.span.end as usize))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_change_signature(
    ask: &Ask,
    symbol: &Value,
    server: &mut Server,
    plan: &Value,
    entries: &[Value],
    files: &mut Files,
    notes: &mut BTreeMap<usize, String>,
    refused: &mut Vec<Refusal>,
) -> Result<Written, String> {
    let mut written = Written { type_what: "the parameter's type", ..Written::default() };
    let decl_path = str_of(symbol, "path");
    let root = files.root.clone();
    let ast = {
        let place = files.place.clone();
        let project = server.project(&place.0, &place.1);
        let db = &project.db;
        project
            .searched()
            .into_iter()
            .find(|(fpath, _)| display_path(&root, fpath) == decl_path)
            .and_then(|(_, entry)| glyph_db::parse_module(db, entry.file).module().cloned())
    };
    let Some(ast) = ast else {
        return Err(format!("{decl_path} holds the declaration and does not parse"));
    };
    let Some(decl) = ast.items.iter().find_map(|d| match d {
        glyph_ast::Decl::Fn(f) if f.name.as_ref() == ask.name => Some(f.clone()),
        _ => None,
    }) else {
        return Err(format!("`{}` in {decl_path} is not a function declaration", ask.name));
    };
    let params: Vec<String> = decl.params.iter().map(|p| p.name.to_string()).collect();
    let n = params.len();
    let body = (decl.body.span.start as usize, decl.body.span.end as usize);
    let body_text = files.open(&decl_path)?.text[body.0..body.1].to_string();
    let decl_entity = format!("{}::{}", ask.module, ask.name);
    let body_sites = |files: &mut Files, name: &str| -> Result<Vec<Value>, String> {
        let f = files.open(&decl_path)?;
        Ok(writes_name(&body_text, name)
            .into_iter()
            .map(|(a, b)| site(&decl_path, &lsp_range(f, body.0 + a, body.0 + b)))
            .collect())
    };

    // The parameter, and whether the change can be made to it.
    let (index, param_text) = match (ask.remove_param, ask.at) {
        (Some(r), _) => {
            if r > n {
                refused.push(Refusal {
                    reason: format!("no parameter {r}: `{decl_entity}` takes {n}, counted from 1"),
                    sites: vec![],
                });
                return Ok(written);
            }
            let name = &params[r - 1];
            let uses = body_sites(files, name)?;
            if !uses.is_empty() {
                refused.push(Refusal {
                    reason: format!(
                        "parameter used: the body of `{decl_entity}` reads `{name}` at the sites listed, so \
                         removing it would leave those reads unbound"
                    ),
                    sites: uses,
                });
                return Ok(written);
            }
            (r - 1, None)
        }
        (None, Some(at)) => {
            if at > n + 1 {
                refused.push(Refusal {
                    reason: format!(
                        "no position {at}: `{decl_entity}` takes {n} {}, so a new one goes at 1 to {}",
                        if n == 1 { "parameter" } else { "parameters" },
                        n + 1
                    ),
                    sites: vec![],
                });
                return Ok(written);
            }
            let name = ask.target.as_str();
            if params.iter().any(|p| p == name) {
                refused.push(Refusal {
                    reason: format!("collision: `{decl_entity}` already has a parameter `{name}`"),
                    sites: vec![],
                });
                return Ok(written);
            }
            let uses = body_sites(files, name)?;
            if !uses.is_empty() {
                refused.push(Refusal {
                    reason: format!(
                        "collision: the body of `{decl_entity}` already writes a name `{name}`, which the new \
                         parameter would shadow or be shadowed by"
                    ),
                    sites: uses,
                });
                return Ok(written);
            }
            (at - 1, Some(format!("{name}: {}", ask.ty.clone().unwrap_or_default())))
        }
        (None, None) => unreachable!("read_ask requires add_param with at, or remove_param"),
    };
    let argument = format!("todo(\"pass {}\")", ask.target);

    let sources = source_sites(server, plan)?;
    let mut in_tests: Vec<Value> = Vec::new();
    let mut dropped: Vec<Value> = Vec::new();
    // Outermost first, so a call nested in an argument that is deleted goes
    // with it.
    let mut order: Vec<(String, usize, usize)> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let path = str_of(e, "path");
        let (s, _) = files.offsets(&path, &e["range"])?;
        order.push((path, s, i));
    }
    order.sort();
    let mut deleted: Vec<(String, usize, usize)> = Vec::new();
    for (_, _, i) in order {
        let e = &entries[i];
        let path = str_of(e, "path");
        let (s, t) = files.offsets(&path, &e["range"])?;
        let is_decl = e["group"] == "declaration";
        let found = sources.get(&key(&path, &e["range"]));
        let (query, item) = match found {
            Some((q, it)) => (q.as_str(), it.clone()),
            None => ("", Value::Null),
        };
        if !is_decl {
            if query == "calls" && item["kind"] == "through_field" {
                refused.push(Refusal {
                    reason: format!(
                        "through a field: this call reaches `{decl_entity}` through `{}`, a member of a record \
                         of functions whose type fixes the signature of every function supplied for it. \
                         Change the member's type instead, so every implementation changes together.",
                        str_of(&item, "field")
                    ),
                    sites: vec![site(&path, &e["range"])],
                });
                continue;
            }
            if query == "impact" && item["relation"] == "REFERENCES" {
                if let Some(slot) = item.get("slot").filter(|s| !s.is_null()) {
                    refused.push(Refusal {
                        reason: format!(
                            "function-typed slot: `{decl_entity}` is supplied here where the type `{}` is \
                             declared (a {} slot), which fixes its signature. Change that type instead, so \
                             every function supplied for it changes together.",
                            str_of(slot, "type"),
                            str_of(slot, "kind").replace('_', " ")
                        ),
                        sites: vec![json!({ "path": path, "range": e["range"], "slot": slot })],
                    });
                    continue;
                }
                let why = match e["consequence"] == "SAFE" {
                    true => "an `import` of the name, which the change leaves as it is".to_string(),
                    false => format!(
                        "a read of `{}` that no function type is compared against; a call through the \
                         binding it initializes is its own entry",
                        ask.name
                    ),
                };
                notes.insert(i, why);
                continue;
            }
        }
        let f = files.open(&path)?;
        let bracket = list::open_after(&f.text, t, b'(');
        let Some(l) = bracket.and_then(|o| list::read(&f.text, o)) else {
            match is_decl {
                true => return Err(format!("the declaration of `{decl_entity}` has no parameter list this refactor can read")),
                false => refused.push(Refusal {
                    reason: format!("this use of `{decl_entity}` is not written as a call `name(...)`, so no argument can be written at it"),
                    sites: vec![site(&path, &e["range"])],
                }),
            }
            continue;
        };
        if !ends_at_its_list(&f.text, t, l.close + 1) {
            return Err(format!(
                "the edit for the entry at {path} {} would end past the list its anchor heads",
                e["range"]
            ));
        }
        written.widened.insert(i, (s, l.close + 1));
        if deleted.iter().any(|(p, a, b)| *p == path && *a <= s && t <= *b) {
            notes.insert(i, "deleted with the argument that holds this call".to_string());
            continue;
        }
        let context = e["context"].clone();
        if is_decl {
            match &param_text {
                None => {
                    let p = list::remove(&l, index);
                    files.add(&path, p)?;
                }
                Some(new) => {
                    let (prim, at) = list::insert(&f.text, &l, index, new);
                    written.type_at = Some((path.clone(), at, at + prim.new.len()));
                    files.add(&path, prim)?;
                }
            }
            continue;
        }
        match &ask.remove_param {
            Some(_) => {
                if index >= l.items.len() {
                    refused.push(Refusal {
                        reason: format!("this call passes {} arguments, so it has no argument {}", l.items.len(), index + 1),
                        sites: vec![site(&path, &e["range"])],
                    });
                    continue;
                }
                let (a, b) = l.items[index];
                let arg = f.text[a..b].to_string();
                if !free_of_effects(&arg) {
                    let at = json!({ "path": path, "range": e["range"], "argument": arg, "context": context });
                    match ask.drop_effects {
                        true => dropped.push(at),
                        false => {
                            refused.push(Refusal {
                                reason: format!(
                                    "an argument with effects: `{arg}` is not a literal, a name or a field read, \
                                     so deleting it drops whatever it does. Pass `drop_effects` to delete it \
                                     anyway; the answer then lists each such site under `dropped_effects`."
                                ),
                                sites: vec![at],
                            });
                            continue;
                        }
                    }
                }
                let p = list::remove(&l, index);
                deleted.push((path.clone(), p.start, p.end));
                files.add(&path, p)?;
            }
            None => {
                if index > l.items.len() {
                    refused.push(Refusal {
                        reason: format!("this call passes {} arguments, so no argument goes at {}", l.items.len(), index + 1),
                        sites: vec![site(&path, &e["range"])],
                    });
                    continue;
                }
                let (prim, _) = list::insert(&f.text, &l, index, &argument);
                files.add(&path, prim)?;
                match context.is_null() {
                    true => written.todos += 1,
                    false => in_tests.push(json!({
                        "path": path,
                        "range": e["range"],
                        "context": context,
                        "why": "a call in a test: `glyph check` reports its `todo` (E0273) once the module's own errors are fixed, and `glyph_verify` does not run tests",
                    })),
                }
            }
        }
    }
    match ask.remove_param {
        Some(r) => {
            written.extra.insert("remove_param".to_string(), json!({ "index": r, "name": params.get(r - 1) }));
            written.extra.insert("dropped_effects".to_string(), json!(dropped));
        }
        None => {
            written.extra.insert(
                "add_param".to_string(),
                json!({ "index": index + 1, "name": ask.target, "type": ask.ty }),
            );
            written.extra.insert("in_tests".to_string(), json!(in_tests));
        }
    }
    Ok(written)
}
