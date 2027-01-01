//! The stdlib signature tables: the only place a `std/` function has a type.
//!
//! The runtime ships TypeScript the checker never parses, so an export these
//! tables hold no row for is `Unknown` at every call site and is checked by
//! `tsc` alone. Everything the checker knows about `fs.read_text` or
//! `array.filter` is written here.
//!
//! They live in their own module because they are a table, not a checking
//! rule. `assign.rs` is where the walk and the diagnostics are, and the two
//! were interleaved: a row added to `std/fs` and a change to object-literal
//! typing landed in the same thousand lines of the same file. Nothing here
//! reads a program. Every function takes the `Prelude` and answers from the
//! module path and the export name alone, which is also what lets
//! `stdlib_signature` publish a signature with no module to walk.

use std::sync::Arc;

use glyph_ast::Ident;
use glyph_resolver::{Prelude, PreludeKind};

use crate::assign::{stdlib_named, stdlib_type_path};
use crate::ty::{FnParam, ParamOwner, Primitive, RecordField, SymbolRef, Ty};

/// The signature the checker models for a stdlib module's exported function,
/// or `None` for a name it does not model.
///
/// `glyph llms --json` asks it per module and per export, so the published
/// stdlib signatures are the checker's own and a name it does not model is
/// reported absent rather than described by hand.
/// Why a stdlib function the checker types at its call has no published
/// signature, or `None` for every other export. `option.from_optional` takes
/// a read that may be absent (D102), which no Glyph type spells: published as
/// `fn<T>(T) -> Option<T>`, it would claim to take any `T`, and the checker
/// refuses most of them (E0267).
pub fn stdlib_signature_withheld(module_key: &str, field: &str) -> Option<&'static str> {
    match (module_key, field) {
        ("std/option", "from_optional") => Some(
            "the parameter is a read that may be absent, which no Glyph type spells (D102): a field \
             declared `f?:` read with a plain dot, or a `?.` chain. The checker types the call as \
             `Option<T>`, `T` the read's type, and refuses any other argument (E0267)",
        ),
        ("std/schema", "schema") => Some(
            "unavailable from Glyph: the second parameter is a TypeScript type predicate (`value is T`), \
             which no Glyph function is, so the checker refuses every call (E0211). Use `T.schema`, the \
             schema Glyph derives from the type `T` and checks",
        ),
        _ => None,
    }
}

pub fn stdlib_signature(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    // The prelude's constructors are typed by the checker as variant
    // constructors, not through `fn_ty`, and published from the same
    // function so the row and the call agree (G895).
    let kind = match (module_key, field) {
        ("std/option", "Some") => Some(PreludeKind::Some),
        ("std/option", "None") => Some(PreludeKind::None),
        ("std/result", "Ok") => Some(PreludeKind::Ok),
        ("std/result", "Err") => Some(PreludeKind::Err),
        _ => None,
    };
    match kind {
        Some(kind) => prelude_constructor_ty(prelude, kind),
        None => fn_ty(prelude, module_key, field),
    }
}

/// `Some`, `None`, `Ok` and `Err` as the runtime declares them
/// (`runtime/std/option.ts`, `runtime/std/result.ts`): `fn<T>(T) ->
/// Option<T>`, `Option<never>`, `fn<T>(T) -> Result<T, never>` and
/// `fn<E>(E) -> Result<never, E>` (G344, D1, record 328).
pub(crate) fn prelude_constructor_ty(prelude: &Prelude, kind: PreludeKind) -> Option<Ty> {
    let param = |module: &str, union: &str, name: &str| Ty::Param {
        name: Ident::from(name),
        owner: ParamOwner::std_type(module, union),
    };
    let generic = |name: &str, payload: Ty, ret: Ty| Ty::Fn {
        params: vec![FnParam { name: None, owned: false, ty: payload, optional: false }],
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: Some(vec![Ident::from(name)]),
    };
    match kind {
        PreludeKind::None => option_ty(prelude, Ty::Never),
        PreludeKind::Some => {
            let t = param("std/option", "Option", "T");
            Some(generic("T", t.clone(), option_ty(prelude, t)?))
        }
        PreludeKind::Ok => {
            let t = param("std/result", "Result", "T");
            Some(generic("T", t.clone(), result_ty(prelude, t, Ty::Never)?))
        }
        PreludeKind::Err => {
            let e = param("std/result", "Result", "E");
            Some(generic("E", e.clone(), result_ty(prelude, Ty::Never, e)?))
        }
        _ => None,
    }
}

/// The signature of a modeled stdlib TS-wrapper function, or `None` for any
/// function not in the table. A parameter is the type the runtime declares,
/// and `Unknown` only where no Glyph type spells it; the gate in
/// `scripts/check_stdlib_signatures.py` lists each such position (G895).
pub(crate) fn fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    // `std/http`'s client functions are `std/fetch`'s (D96), so one row
    // answers for both spellings.
    let module_key = crate::ty::stdlib_function_module(module_key, field);
    // `std/nullable` (D45): the explicit bridge between `T | null` and
    // `Option<T>`. `T` rides on the argument the way `array.find`'s does, so
    // `to_option` hands the exhaustiveness checker a real `Option<T>` and
    // `from_option` a `Nullable<T>` that no `Option` slot accepts.
    if module_key == "std/nullable" {
        let t = || Ty::Param {
            name: Ident::from("T"),
            owner: ParamOwner::std_callable(module_key, field),
        };
        // `none` and `of` are the constructors (G599): before them the only
        // way to write a `Nullable` was `from_option`, which says nothing
        // about where the value came from. `none`'s `T` appears in no
        // argument, so it is the written type argument or undecided.
        let (params, ret) = match field {
            "to_option" => (vec![nullable_ty(prelude, t())?], option_ty(prelude, t())?),
            "from_option" => (vec![option_ty(prelude, t())?], nullable_ty(prelude, t())?),
            "is_null" => (vec![nullable_ty(prelude, t())?], Ty::Prim(Primitive::Bool)),
            "none" => (Vec::new(), nullable_ty(prelude, t())?),
            "of" => (vec![t()], nullable_ty(prelude, t())?),
            _ => return None,
        };
        return Some(Ty::Fn {
            params: params.into_iter().map(required).collect(),
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        });
    }

    // `std/option`'s transforms, module functions rather than methods on
    // `Option` (record 281). `map`'s callback is synchronous, as
    // `array.map`'s is (G99), so an `async fn` is refused at the argument.
    // `unwrap_or` binds `T` from the option, so a default of another type is
    // refused rather than widening the result. `ok_or` binds `T` from the
    // option and `E` from the error it is given (G873).
    if module_key == "std/option" && matches!(field, "map" | "ok_or" | "unwrap_or") {
        let param = |name: &str| Ty::Param {
            name: Ident::from(name),
            owner: ParamOwner::std_callable(module_key, field),
        };
        let (params, ret) = match field {
            "map" => (
                vec![
                    option_ty(prelude, param("T"))?,
                    Ty::Fn {
                        params: vec![required(param("T"))],
                        return_ty: Arc::new(param("U")),
                        is_async: false,
                        type_params: None,
                    },
                ],
                option_ty(prelude, param("U"))?,
            ),
            "ok_or" => (
                vec![option_ty(prelude, param("T"))?, param("E")],
                result_ty(prelude, param("T"), param("E"))?,
            ),
            _ => (vec![option_ty(prelude, param("T"))?, param("T")], param("T")),
        };
        return Some(Ty::Fn {
            params: params.into_iter().map(required).collect(),
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        });
    }

    // `result.all(results)` collects the `Ok` values, or answers the first
    // `Err`, as `runtime/std/result.ts` declares it (G895).
    if (module_key, field) == ("std/result", "all") {
        let param = |name: &str| Ty::Param {
            name: Ident::from(name),
            owner: ParamOwner::std_callable(module_key, field),
        };
        let results = array_ty(prelude, result_ty(prelude, param("T"), param("E"))?)?;
        let ret = result_ty(prelude, array_ty(prelude, param("T"))?, param("E"))?;
        return Some(Ty::Fn {
            params: vec![required(results)],
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        });
    }

    // The CLDR plural category is the reason `std/intl` exists. Modeling the
    // return as the closed six-member literal union is what makes a `match`
    // over it exhaustive without a catch-all (D30); as a bare `string` it
    // would be E0218, whose advice is to add an `else`, and an `else` over a
    // plural category is how a locale's `few` silently renders as `other`.
    if module_key == "std/intl"
        && matches!(field, "plural_category" | "ordinal_category")
    {
        return Some(Ty::Fn {
            params: vec![required(Ty::Prim(Primitive::String)), required(Ty::Prim(Primitive::Number))],
            return_ty: Arc::new(Ty::StringLiteralUnion(vec![
                "zero".to_string(),
                "one".to_string(),
                "two".to_string(),
                "few".to_string(),
                "many".to_string(),
                "other".to_string(),
            ])),
            is_async: false,
            type_params: None,
        });
    }

    // `std/decimal`'s two constructors. Modeled so a `Decimal` is a type the
    // checker holds rather than `Unknown`: a `Decimal` is an object whose text
    // is its `to_string()`, and `${d}` prints `[object Object]`, which D54
    // refuses only for a value the checker can see is one. `zero` is a value,
    // not a function, and this table types functions, so it stays `Unknown`.
    if module_key == "std/decimal" {
        let decimal = || stdlib_named("decimal", "Decimal");
        let (params, ret) = match field {
            "decimal" => (
                vec![required(Ty::Prim(Primitive::String))],
                result_ty(prelude, decimal(), Ty::Prim(Primitive::String))?,
            ),
            "from_int" => (
                vec![
                    required(Ty::Prim(Primitive::Number)),
                    required(Ty::Prim(Primitive::Number)),
                ],
                decimal(),
            ),
            _ => return None,
        };
        return Some(Ty::Fn {
            params,
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        });
    }

    // `json.stringify(value, options?)` -> string. The sixth and last of the
    // trailing-optional functions G39 named: modelable now that the arity
    // check understands a minimum and a maximum, so its result stops being
    // `Unknown` and a program that matches or concatenates it is checked.
    // The options are `{ indent?: number }`, as the runtime declares them
    // (G895); the value is anything, as it is there.
    if (module_key, field) == ("std/json", "stringify") {
        let options = Ty::Record {
            fields: vec![RecordField {
                name: Ident::from("indent"),
                ty: Ty::Prim(Primitive::Number),
                optional: true,
            }],
        };
        return Some(Ty::Fn {
            params: vec![required(Ty::Unknown), optional(options)],
            return_ty: Arc::new(Ty::Prim(Primitive::String)),
            is_async: false,
            type_params: None,
        });
    }

    // `json.parse<T>(text) -> Result<T, Array<Issue>>`, the runtime's own
    // declaration. This is the call untrusted text enters a program through,
    // and while it had no row its result was `Unknown`: `let user: User =
    // json.parse(body)` passed every Glyph stage and only `tsc` refused it
    // (G289), and a `match` over it had no scrutinee type to be exhaustive
    // against.
    //
    // `T` is written at the call or nowhere: the one argument is a `string`,
    // so there is nothing to infer it from. `explicit_type_params` names it,
    // and the call site binds it to the written type argument or, with none
    // written, to `unknown`. The emitter writes that `unknown` out
    // (`json.parse<unknown>(body)`), so the TypeScript binds the same type
    // and a contextual one cannot rebind it: left out, `tsc` inferred `T`
    // from where the result went, and `let a: Result<User, Array<Issue>> =
    // json.parse(body)` was a cast with no `as` (record 89).
    // `json.parse<User>(body)` is therefore a `Result<User, Array<Issue>>`,
    // and the bare call a `Result<unknown, Array<Issue>>` that no record
    // annotation accepts.
    if (module_key, field) == ("std/json", "parse") {
        let t = Ty::Param {
            name: Ident::from("T"),
            owner: ParamOwner::std_callable(module_key, field),
        };
        return Some(Ty::Fn {
            params: vec![required(Ty::Prim(Primitive::String))],
            return_ty: Arc::new(result_ty(prelude, t, issues_ty(prelude)?)?),
            is_async: false,
            type_params: None,
        });
    }

    // `json.parse_with<T>(text, schema: Schema<T>) -> Result<T, Array<Issue>>`,
    // `json.parse`'s sibling and the form `json.parse<T>` lowers to. With no
    // row its result was `Unknown`, so `let u: User = json.parse_with(body,
    // s)` passed `glyph check --no-tsc` and only `tsc` refused it (G298).
    //
    // `T` rides on the schema, so `s: Schema<User>` binds it. A schema the
    // checker holds no type for (`User.schema` is one) binds nothing, and
    // then `T` is the written type argument or undecided: the call still
    // returns a `Result`, which no record annotation accepts, but the `Ok`
    // payload is not claimed to be `unknown` when it is a `User` at run time.
    if (module_key, field) == ("std/json", "parse_with") {
        let t = || Ty::Param {
            name: Ident::from("T"),
            owner: ParamOwner::std_callable(module_key, field),
        };
        return Some(Ty::Fn {
            params: vec![
                required(Ty::Prim(Primitive::String)),
                required(schema_ty(prelude, t())?),
            ],
            return_ty: Arc::new(result_ty(prelude, t(), issues_ty(prelude)?)?),
            is_async: false,
            type_params: None,
        });
    }

    // Option-returning accessors for untrusted request input. Modeling the
    // return as `Option<string>` gives the caller a `match` the
    // exhaustiveness checker understands, so a missing header or query
    // parameter can't be read as if it were present.
    // `json.discriminant(value, field)` reads `field` off an `unknown`, so
    // the value is anything and the field name a `string`, as the runtime
    // declares them (G895).
    if (module_key, field) == ("std/json", "discriminant") {
        return Some(Ty::Fn {
            params: vec![required(Ty::Unknown), required(Ty::Prim(Primitive::String))],
            return_ty: Arc::new(option_ty(prelude, Ty::Prim(Primitive::String))?),
            is_async: false,
            type_params: None,
        });
    }
    if let Some(sig) = http_server_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }

    // `range(count)` / `range_from(start, end) -> Array<int>`: the counted
    // loop. Modeled so `for i in array.range(n)` binds `i` instead of falling
    // back to `Unknown`. The runtime truncates both bounds, so every element
    // is whole and the element type is `int` (G947, record 433); the
    // parameters stay `number`.
    if let Some(arity) = match (module_key, field) {
        ("std/array", "range") => Some(1),
        ("std/array", "range_from") => Some(2),
        _ => None,
    } {
        let return_ty = array_ty(prelude, Ty::Prim(Primitive::Int))?;
        let params = (0..arity)
            .map(|_| FnParam {
                name: None,
                owned: false,
                ty: Ty::Prim(Primitive::Number),
            optional: false,
            })
            .collect();
        return Some(Ty::Fn {
            params,
            return_ty: Arc::new(return_ty),
            is_async: false,
            type_params: None,
        });
    }

    // `fetch_of(url, method)` builds the request record `send` takes. Modeled
    // so the record a program threads through carries its type, and a
    // misspelled field on it is a Glyph error rather than a `tsc` one.
    if let ("std/fetch", "fetch_of") = (module_key, field) {
        let params = (0..2)
            .map(|_| FnParam {
                name: None,
                owned: false,
                ty: Ty::Prim(Primitive::String),
            optional: false,
            })
            .collect();
        return Some(Ty::Fn {
            params,
            return_ty: Arc::new(stdlib_named("fetch", "Fetch")),
            is_async: false,
            type_params: None,
        });
    }

    if let Some(sig) = socket_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = url_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }

    if let Some(sig) = string_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = array_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = record_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = fs_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = io_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = math_fn_ty(module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = bigint_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = path_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = time_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = regex_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = process_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = timers_fn_ty(module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = socket_event_fn_ty(module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = task_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = sqlite_fn_ty(module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = host_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = state_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = codec_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = intl_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = log_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = generator_fn_ty(prelude, module_key, field) {
        return Some(sig);
    }
    if let Some(sig) = taint_fn_ty(module_key, field) {
        return Some(sig);
    }

    // (parameters, ok, err, is_async). Each parameter is the type the
    // runtime declares (G895); a `body: unknown` stays `unknown`.
    let string = || Ty::Prim(Primitive::String);
    let number = || Ty::Prim(Primitive::Number);
    let (params, ok, err, is_async): (Vec<Ty>, Ty, Ty, bool) = match (module_key, field) {
        // Without an entry here the return type is unknown, D30
        // exhaustiveness never fires, and a `match` with only an `Ok` arm
        // builds clean, passes `tsc --strict`, and throws at run time. The
        // accessor exists so a failure is a value you must handle, so the
        // checker has to know its shape.
        ("std/fetch", "to_text") => (
            vec![stdlib_named("fetch", "Response")],
            Ty::Prim(Primitive::String),
            Ty::Prim(Primitive::String),
            false,
        ),
        ("std/fetch", "get") => (
            vec![string()],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        // The bounded form: one `Fetch` record carrying the timeout and the
        // redirect policy, rather than optional trailing arguments the
        // checker cannot model.
        ("std/fetch", "send") => (
            vec![stdlib_named("fetch", "Fetch")],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        ("std/fetch", "head") => (
            vec![string()],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        ("std/fetch", "post") => (
            vec![string(), Ty::Unknown],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        ("std/fetch", "put") => (
            vec![string(), Ty::Unknown],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        ("std/fetch", "patch") => (
            vec![string(), Ty::Unknown],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        ("std/fetch", "del") => (
            vec![string()],
            stdlib_named("fetch", "Response"),
            stdlib_named("fetch", "HttpError"),
            true,
        ),
        // Every `std/bytes` entry that can fail does so for the same reason:
        // the input is not the thing it claims to be. `from_array` over a
        // 256, `to_text` over a PNG, `from_hex` over a typo. A silent
        // truncation is what the alternative would be, so each is a
        // `Result` and Glyph holds the caller to matching it.
        // Each takes what the runtime declares (G895): the encoded text, or
        // the byte values.
        ("std/bytes", "from_array") => (
            vec![array_ty(prelude, number())?],
            stdlib_named("bytes", "Bytes"),
            stdlib_named("bytes", "BytesError"),
            false,
        ),
        ("std/bytes", "from_hex")
        | ("std/bytes", "from_base64")
        | ("std/bytes", "from_base64url")
        | ("std/bytes", "from_base32") => (
            vec![string()],
            stdlib_named("bytes", "Bytes"),
            stdlib_named("bytes", "BytesError"),
            false,
        ),
        // Async, and it resolves when the server stops rather than when it
        // starts, so `Err` is how a port already in use arrives. Modeled so
        // a caller that forgets to match the failure is E0200 rather than a
        // silently ignored bind error.
        // Resolves when the socket is bound, so `Ok` means the port is yours.
        // A fourth argument may follow, the options record below.
        ("std/websocket", "listen") => (
            vec![string(), number(), sync_void(vec![stdlib_named("websocket", "Socket")])],
            stdlib_named("websocket", "Server"),
            stdlib_named("net", "ServerError"),
            true,
        ),
        // Resolves when the socket is bound, so `Ok` means the port is yours.
        // The error is structured: `in_use` and `denied` lead to different
        // decisions, and scraping that out of a message string is what
        // `ServerError` exists to avoid.
        // Node's HTTP server is a TCP server, so this hands back the same
        // `net.Server` and is stopped by the same `net.stop`. The handler
        // is the runtime's `Handler`, which returns a `Result` or a promise
        // of one, so it takes a sync and an async function alike. The row
        // writes the sync form, and `EITHER_KIND_PARAMS` lets the call take
        // the async one too (G895).
        ("std/http", "listen") => (
            vec![
                string(),
                number(),
                Ty::Fn {
                    params: vec![required(stdlib_named("http", "Request"))],
                    return_ty: Arc::new(result_ty(prelude, stdlib_named("fetch", "Response"), string())?),
                    is_async: false,
                    type_params: None,
                },
            ],
            stdlib_named("net", "Server"),
            stdlib_named("net", "ServerError"),
            true,
        ),
        ("std/net", "listen") => (
            vec![string(), number(), sync_void(vec![stdlib_named("net", "Socket")])],
            stdlib_named("net", "Server"),
            stdlib_named("net", "ServerError"),
            true,
        ),
        ("std/url", "parse") => (
            vec![string()],
            stdlib_named("url", "Url"),
            Ty::Prim(Primitive::String),
            false,
        ),
        // `join(base, relative)`, so two.
        ("std/url", "join") => (
            vec![string(), string()],
            stdlib_named("url", "Url"),
            Ty::Prim(Primitive::String),
            false,
        ),
        ("std/url", "decode_component") => (
            vec![string()],
            Ty::Prim(Primitive::String),
            Ty::Prim(Primitive::String),
            false,
        ),
        // Every lookup is async and every one fails for ordinary reasons, so
        // the caller is held to matching them rather than being handed a
        // throw from a name resolution.
        ("std/dns", "lookup") => (vec![string()], Ty::Prim(Primitive::String), Ty::Prim(Primitive::String), true),
        ("std/dns", "ipv4") | ("std/dns", "ipv6") | ("std/dns", "text") => (
            vec![string()],
            array_ty(prelude, Ty::Prim(Primitive::String))?,
            Ty::Prim(Primitive::String),
            true,
        ),
        ("std/dns", "mail") => (
            vec![string()],
            array_ty(prelude, stdlib_named("dns", "MailHost"))?,
            Ty::Prim(Primitive::String),
            true,
        ),
        // Resolves after the handshake, so an `Ok` means the peer's
        // certificate was accepted. Three arguments: the deadline is
        // required, because a dial with no bound can hang forever with no
        // handle to abort it.
        ("std/tls", "connect") => (
            vec![string(), number(), number()],
            stdlib_named("net", "Socket"),
            Ty::Prim(Primitive::String),
            true,
        ),
        ("std/bytes", "to_text") => (
            vec![stdlib_named("bytes", "Bytes")],
            Ty::Prim(Primitive::String),
            stdlib_named("bytes", "BytesError"),
            false,
        ),
        _ => return None,
    };
    let return_ty = result_ty(prelude, ok, err)?;
    let mut params: Vec<FnParam> = params.into_iter().map(required).collect();
    // `websocket.listen(host, port, on_connection, options?)`: the largest
    // message a connection may hold, as the runtime declares the record, and
    // the two timeouts (G951). Left out, the server keeps its default of
    // 8 MiB, a 10 000 ms handshake deadline and no idle timeout. The timeouts
    // are whole milliseconds, so they are `int`.
    if (module_key, field) == ("std/websocket", "listen") {
        let field = |name: &str, ty: Ty| RecordField {
            name: Ident::from(name),
            ty,
            optional: true,
        };
        params.push(optional(Ty::Record {
            fields: vec![
                field("max_message_bytes", number()),
                field("handshake_timeout_ms", Ty::Prim(Primitive::Int)),
                field("idle_timeout_ms", Ty::Prim(Primitive::Int)),
            ],
        }));
    }
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(return_ty),
        is_async,
        type_params: None,
    })
}

/// The signature of a `std/string` function whose arity is fixed.
///
/// Returns only: every parameter stays `Unknown`, matching the invariant the
/// rest of this table keeps, so modeling `std/string` introduces no new
/// argument-type diagnostic. The value is the return — `string.split(s,
/// ",")` is now decidably an `Array<string>`, which is what lets a
/// two-binding `for` over it bind a numeric index instead of falling back to
/// the record (`Object.entries`) lowering, and what lets a `let` bound to it
/// carry an element type forward without a hand-written annotation.
///
/// Deliberately absent: `slice`, `index_of`, `pad_start`, `pad_end`. Each
/// takes an optional trailing argument, and `Expr::Call` reports E0213
/// whenever `params.len() != args.len()`, so modeling them here would report
/// a false arity error on every call that omits the last argument. They are
/// modeled once that check understands a minimum and a maximum.
pub(crate) fn string_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/string" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let count = || Ty::Prim(Primitive::Number);
    // A length, an index or a code point: `s.length`, `indexOf` and
    // `codePointAt` answer whole numbers only, so the returns are `int`
    // (G947, record 433). A parameter stays `number`, as the runtime takes it.
    let whole = || Ty::Prim(Primitive::Int);
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        // The one parameter in this module that is `unknown`:
        // `runtime/std/string.ts` declares it `(value: unknown)`. The row
        // does not decide what may be rendered; D54 does, at the call, by
        // the rule that judges a `${}` (E0237).
        "from" => (vec![required(Ty::Unknown)], string()),
        // The parts are strings, as the runtime declares them (G895). An
        // un-annotated lambda's return is read from its body now, so
        // `array.map(xs, fn(i: Note) { i.message })` is an `Array<string>`
        // and lands here as one.
        "join" => (
            vec![required(array_ty(prelude, string())?), required(string())],
            string(),
        ),
        "split" => (
            vec![required(string()), required(string())],
            array_ty(prelude, string())?,
        ),
        // Each whole character, as `for c in s` steps (0.1.298).
        "chars" => (vec![required(string())], array_ty(prelude, string())?),
        "len" => (vec![required(string())], whole()),
        "trim" | "trim_start" | "trim_end" | "lower" | "upper" => {
            (vec![required(string())], string())
        }
        "contains" | "starts_with" | "ends_with" => (
            vec![required(string()), required(string())],
            Ty::Prim(Primitive::Bool),
        ),
        "repeat" => (vec![required(string()), required(count())], string()),
        "replace_all" => (
            vec![required(string()), required(string()), required(string())],
            string(),
        ),
        // The four with a trailing optional argument. `index_of` is the one
        // G39 was really about: unmodeled, its `Option<number>` was
        // `Unknown`, so a `match` over it skipped D9 exhaustiveness and a
        // missing `None` arm threw at run time on a clean build.
        "index_of" => (
            vec![required(string()), required(string()), optional(count())],
            option_ty(prelude, whole())?,
        ),
        "slice" => (
            vec![required(string()), required(count()), optional(count())],
            string(),
        ),
        // The whole code point that starts at a code-unit index, or `None`
        // (G392, decision record 154): the `Option` forms of `s.at(i)` and
        // `s.codePointAt(i)`, which never hand back half a surrogate pair.
        "char_at" => (
            vec![required(string()), required(count())],
            option_ty(prelude, string())?,
        ),
        "code_point_at" => (
            vec![required(string()), required(count())],
            option_ty(prelude, whole())?,
        ),
        // The pad is a string and the width is a number, which is the pair a
        // caller gets backwards: `string.pad_start(s, "0", 4)` was two
        // `unknown`s and is now the error it reads as.
        "pad_start" | "pad_end" => (
            vec![required(string()), required(count()), optional(string())],
            string(),
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/time` export.
///
/// Instants are epoch milliseconds, which is a `number`, so most of this
/// module is number in, number out and the one thing worth saying is which
/// arguments are instants and which are counts. `parse_iso` answers an
/// `Option<number>`, so a string that is not a timestamp is a `None` the
/// caller has to match rather than a `NaN` that propagates.
///
/// `Duration` is not a function: it is the constant whose `ms` builds the
/// one `sleep` takes, so it answers a record with that single method.
///
/// `debounce` is variadic over its wrapped function's arguments (`A extends
/// ReadonlyArray<unknown>` in `runtime/std/time.ts`), and Glyph has no
/// variadic type parameter to write that with. The row is `fn<F>(Duration,
/// F) -> F`, and `F` takes only a function (`FUNCTION_VALUE_PARAMS`): any
/// function, of any arity and any return. The result has its parameters and
/// returns `void` (`function_value_result`, record 392). Anything else is
/// E0211 naming "a function" (G895, record 391).
pub(crate) fn time_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/time" {
        return None;
    }
    let n = || Ty::Prim(Primitive::Number);
    // Epoch milliseconds from the clock or a parsed date are whole, so they
    // are `int` (G947, record 433). The calendar fields stay `number`, as
    // the roundings do (D31): an instant outside `Date`'s range gives `NaN`.
    // `add_days` and `add_hours` take a `number` of days or hours.
    let whole = || Ty::Prim(Primitive::Int);
    let duration = || stdlib_named("time", "Duration");
    match field {
        "Duration" => Some(Ty::Record {
            fields: vec![RecordField {
                name: Ident::from("ms"),
                ty: Ty::Fn {
                    params: vec![required(n())],
                    return_ty: Arc::new(duration()),
                    is_async: false,
                    type_params: None,
                },
                optional: false,
            }],
        }),
        "now" => Some(Ty::Fn {
            params: Vec::new(),
            return_ty: Arc::new(whole()),
            is_async: false,
            type_params: None,
        }),
        // Async, so the row carries the resolved type and `is_async`, the way
        // the `std/http` rows do.
        "sleep" => Some(Ty::Fn {
            params: vec![required(duration())],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: true,
            type_params: None,
        }),
        "format_iso" => Some(Ty::Fn {
            params: vec![required(n())],
            return_ty: Arc::new(Ty::Prim(Primitive::String)),
            is_async: false,
            type_params: None,
        }),
        "parse_iso" => Some(Ty::Fn {
            params: vec![required(Ty::Prim(Primitive::String))],
            return_ty: Arc::new(option_ty(prelude, whole())?),
            is_async: false,
            type_params: None,
        }),
        "add_days" | "add_hours" => Some(Ty::Fn {
            params: vec![required(n()), required(n())],
            return_ty: Arc::new(n()),
            is_async: false,
            type_params: None,
        }),
        "year" | "month" | "day" => Some(Ty::Fn {
            params: vec![required(n())],
            return_ty: Arc::new(n()),
            is_async: false,
            type_params: None,
        }),
        "debounce" => {
            let f = Ty::Param {
                name: Ident::from("F"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            Some(Ty::Fn {
                params: vec![required(duration()), required(f.clone())],
                return_ty: Arc::new(f),
                is_async: false,
                type_params: None,
            })
        }
        _ => None,
    }
}

/// The signature of a `std/regex` function, and of a `std/html` one.
///
/// Every regex function but `escape` and `from_trusted` is `(pattern, text)`,
/// in that order. That order is the whole reason these are worth a row: the
/// receiver-first order the rest of the standard library uses would put the
/// text first, and swapping them silently searches the pattern for the text.
/// What a row catches is a non-string in either slot, and the returns, which
/// differ in a way a caller has to know: `find_first` answers `""` and not an
/// `Option`, while `captures_all` answers an array of arrays.
///
/// The pattern is a `regex.Pattern` (D52 as widened for G409): a `string`
/// whose text is fixed when the program is written, held to the constant rule
/// at E0239 and checked for validity at E0276. `escape` answers one, since a
/// pattern that matches exactly its text is valid whatever the text holds.
/// A pattern decided at run time goes through `from_trusted`, which takes a
/// `taint.Trusted<string>` and answers `Result<regex.Regex, regex.RegexError>`,
/// and the `*_with` functions take that `regex.Regex` in the pattern's place:
/// Glyph has no overloads, so each is its own name.
///
/// `replace_all` inserts its replacement as written. A replacement that uses
/// `$&`, `$1` or `$$` goes through `replace_all_template`, whose template is a
/// `regex.Template`, held to the same constant rule (G921).
pub(crate) fn regex_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let string = || Ty::Prim(Primitive::String);
    if module_key == "std/html" {
        let html = || stdlib_named("html", "Html");
        let (params, ret): (Vec<FnParam>, Ty) = match field {
            "escape" => (vec![required(string())], string()),
            "text" => (vec![required(string())], html()),
            "raw" => (vec![required(trusted_string())], html()),
            // Markup the program writes: a constant under D52's rule (G920).
            "markup" => (vec![required(stdlib_named("html", "Markup"))], html()),
            "join" => (vec![required(array_ty(prelude, html())?)], html()),
            _ => return None,
        };
        return Some(Ty::Fn {
            params,
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        });
    }
    if module_key != "std/regex" {
        return None;
    }
    let pattern = || stdlib_named("regex", "Pattern");
    let regex = || stdlib_named("regex", "Regex");
    let template = || stdlib_named("regex", "Template");
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        "matches" => (
            vec![required(pattern()), required(string())],
            Ty::Prim(Primitive::Bool),
        ),
        "matches_with" => (
            vec![required(regex()), required(string())],
            Ty::Prim(Primitive::Bool),
        ),
        "find_first" => (vec![required(pattern()), required(string())], string()),
        "find_first_with" => (vec![required(regex()), required(string())], string()),
        "find_all" | "captures" | "split" => (
            vec![required(pattern()), required(string())],
            array_ty(prelude, string())?,
        ),
        "find_all_with" | "captures_with" | "split_with" => (
            vec![required(regex()), required(string())],
            array_ty(prelude, string())?,
        ),
        "captures_all" => (
            vec![required(pattern()), required(string())],
            array_ty(prelude, array_ty(prelude, string())?)?,
        ),
        "captures_all_with" => (
            vec![required(regex()), required(string())],
            array_ty(prelude, array_ty(prelude, string())?)?,
        ),
        "replace_all" => (
            vec![required(pattern()), required(string()), required(string())],
            string(),
        ),
        "replace_all_with" => (
            vec![required(regex()), required(string()), required(string())],
            string(),
        ),
        // A replacement read as a template is a constant (G921).
        "replace_all_template" => (
            vec![required(pattern()), required(string()), required(template())],
            string(),
        ),
        "replace_all_template_with" => (
            vec![required(regex()), required(string()), required(template())],
            string(),
        ),
        // `escape(text)` takes the text alone: it makes a pattern of it.
        "escape" => (vec![required(string())], pattern()),
        "from_trusted" => (
            vec![required(trusted_string())],
            result_ty(prelude, regex(), stdlib_named("regex", "RegexError"))?,
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// `taint.Trusted<string>`, the one way text decided at run time reaches a
/// sink that reads it as code or markup.
fn trusted_string() -> Ty {
    Ty::App {
        base: Arc::new(stdlib_named("taint", "Trusted")),
        args: vec![Ty::Prim(Primitive::String)],
    }
}

/// The signature of a `std/process` export.
///
/// `env` is the one that changes what a program has to write: an environment
/// variable that is not set is a `None`, so reading one is a match and not a
/// string that turns out to be undefined three frames later.
pub(crate) fn process_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/process" {
        return None;
    }
    let n = || Ty::Prim(Primitive::Number);
    let string = || Ty::Prim(Primitive::String);
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        "args" => (Vec::new(), array_ty(prelude, string())?),
        // The return is `never` (D47): the call does not come back. A `match`
        // arm that exits contributes nothing to the arms' join, so the arm
        // beside it decides the match's type, which is what `tsc` reads too.
        // `void` would make that arm disagree with a value-producing one.
        "exit" => (vec![required(n())], Ty::Never),
        // Node takes only an integer here and throws on anything else, so
        // the parameter is `int` (G947, record 434 section 1).
        "set_exit_code" => (vec![required(Ty::Prim(Primitive::Int))], Ty::Prim(Primitive::Void)),
        // Node refuses an exit code that is not an integer, so the code it
        // holds is whole (G947).
        "exit_code" => (Vec::new(), Ty::Prim(Primitive::Int)),
        "env" => (
            vec![required(string())],
            option_ty(prelude, string())?,
        ),
        "cwd" => (Vec::new(), string()),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/timers` export.
///
/// The handle `after` and `every` hand back is opaque: a program only passes
/// it to `cancel` or `unref`, so it is a named type with no fields rather
/// than anything a caller reads. The delay is milliseconds, a plain number,
/// which is what tells `timers.sleep` apart from `time.sleep` and its
/// `Duration`.
/// The signature of a `std/task` export the checker models.
///
/// Only `detach` (D51). It is the sanctioned way to start work without
/// waiting, so its row is what makes `task.detach(...)` a plain `void` call
/// rather than a pending value of its own, and what holds its argument to an
/// `async fn() -> void`: a sync function there would be started and finished
/// before `detach` could watch it for a failure, and a pending value there
/// (`task.detach(save(1))`) has already been started, which is E0238.
///
/// The joins (`all`, `race`, `pool` and the settled pair) take an array of
/// thunks the runtime declares as returning `T | Promise<T>`, so each element
/// is a thunk of either kind (`EITHER_KIND_PARAMS`, G895). The row writes the
/// sync form, `Array<fn() -> T>`, and `T` is each thunk's settled return: `T`
/// for a sync thunk, the awaited value for an async one. Each join is async
/// and its row carries the resolved type, the way the `std/http` rows do.
/// `all_settled` and `pool_settled` answer one `task.Settled<T>` per thunk.
pub(crate) fn task_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/task" {
        return None;
    }
    if field == "detach" {
        return Some(Ty::Fn {
            params: vec![required(Ty::Fn {
                params: Vec::new(),
                return_ty: Arc::new(Ty::Prim(Primitive::Void)),
                is_async: true,
                type_params: Some(Vec::new()),
            })],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: None,
        });
    }
    let t = || Ty::Param {
        name: Ident::from("T"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let thunks = || {
        array_ty(
            prelude,
            Ty::Fn {
                params: Vec::new(),
                return_ty: Arc::new(t()),
                is_async: false,
                type_params: None,
            },
        )
    };
    let settled = || Ty::App {
        base: Arc::new(stdlib_named("task", "Settled")),
        args: vec![t()],
    };
    let limit = || Ty::Prim(Primitive::Number);
    let (params, ret) = match field {
        "all" => (vec![thunks()?], array_ty(prelude, t())?),
        "race" => (vec![thunks()?], t()),
        "pool" => (vec![limit(), thunks()?], array_ty(prelude, t())?),
        "all_settled" => (vec![thunks()?], array_ty(prelude, settled())?),
        "pool_settled" => (vec![limit(), thunks()?], array_ty(prelude, settled())?),
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: true,
        type_params: None,
    })
}

/// The rows of `std/bytes` that do not return a `Result`, and of
/// `std/crypto` and `std/encoding`, as `runtime/std/bytes.ts`,
/// `runtime/std/crypto.ts` and `runtime/std/encoding.ts` declare them
/// (G895). Each takes and answers a `string`, a `number` or the opaque
/// `bytes.Bytes`; `bytes.slice`'s end may be left out.
pub(crate) fn codec_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let string = || Ty::Prim(Primitive::String);
    let number = || Ty::Prim(Primitive::Number);
    let boolean = || Ty::Prim(Primitive::Bool);
    let bytes = || stdlib_named("bytes", "Bytes");
    // A length, an index and an octet are whole, so they are `int` (G947).
    let whole = || Ty::Prim(Primitive::Int);
    let (params, ret): (Vec<FnParam>, Ty) = match (module_key, field) {
        ("std/bytes", "from_text") => (vec![required(string())], bytes()),
        ("std/bytes", "len") => (vec![required(bytes())], whole()),
        ("std/bytes", "get") => (vec![required(bytes()), required(number())], option_ty(prelude, whole())?),
        ("std/bytes", "slice") => (vec![required(bytes()), required(number()), optional(number())], bytes()),
        ("std/bytes", "concat") => (vec![required(bytes()), required(bytes())], bytes()),
        ("std/bytes", "join") => (vec![required(array_ty(prelude, bytes())?)], bytes()),
        ("std/bytes", "equals" | "starts_with") => (vec![required(bytes()), required(bytes())], boolean()),
        ("std/bytes", "index_of") => (vec![required(bytes()), required(bytes())], option_ty(prelude, whole())?),
        ("std/bytes", "to_array") => (vec![required(bytes())], array_ty(prelude, whole())?),
        ("std/bytes", "to_hex" | "to_base64" | "to_base64url" | "to_base32") => (vec![required(bytes())], string()),
        ("std/crypto", "sha1" | "sha256" | "sha512") => (vec![required(string())], string()),
        ("std/crypto", "sha1_bytes" | "sha256_bytes" | "sha512_bytes") => (vec![required(bytes())], bytes()),
        ("std/crypto", "hmac_sha1" | "hmac_sha256" | "hmac_sha512") => {
            (vec![required(string()), required(string())], string())
        }
        ("std/crypto", "hmac_sha1_bytes" | "hmac_sha256_bytes" | "hmac_sha512_bytes") => {
            (vec![required(bytes()), required(bytes())], bytes())
        }
        // A count of octets is whole (G956): a fractional one is refused here,
        // and a negative one throws a `RangeError` at run time.
        ("std/crypto", "random_bytes") => (vec![required(Ty::Prim(Primitive::Int))], bytes()),
        ("std/crypto", "random_hex") => (vec![required(Ty::Prim(Primitive::Int))], string()),
        ("std/crypto", "random_uuid") => (Vec::new(), string()),
        ("std/crypto", "timing_safe_equal") => (vec![required(bytes()), required(bytes())], boolean()),
        (
            "std/encoding",
            "base64_encode" | "base64_decode" | "base64url_encode" | "base64url_decode" | "hex_encode" | "hex_decode",
        ) => (vec![required(string())], string()),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The `std/intl` formatters, as `runtime/std/intl.ts` declares them
/// (G895). The two category functions have their own row above, for their
/// closed return. `relative_time`'s unit is the runtime's literal union.
pub(crate) fn intl_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/intl" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let number = || Ty::Prim(Primitive::Number);
    let (params, ret): (Vec<Ty>, Ty) = match field {
        "best_locale" => (vec![array_ty(prelude, string())?], string()),
        "compare" => (vec![string(), string(), string()], number()),
        "format_currency" => (vec![string(), number(), string()], string()),
        "format_date" | "format_datetime" | "format_number" | "format_percent" => (vec![string(), number()], string()),
        "format_fixed" => (vec![string(), number(), number()], string()),
        "format_list" => (vec![string(), array_ty(prelude, string())?], string()),
        "relative_time" => (
            vec![
                string(),
                number(),
                Ty::StringLiteralUnion(
                    ["year", "quarter", "month", "week", "day", "hour", "minute", "second"]
                        .iter()
                        .map(|u| u.to_string())
                        .collect(),
                ),
            ],
            string(),
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The `std/log` functions, as `runtime/std/log.ts` declares them (G895).
/// `with_fields` takes the runtime's `Level`, a literal union, and fields of
/// any value.
pub(crate) fn log_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/log" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let params = match field {
        "debug" | "info" | "warn" | "error" => vec![string()],
        "with_fields" => vec![
            Ty::StringLiteralUnion(["debug", "info", "warn", "error"].iter().map(|l| l.to_string()).collect()),
            string(),
            record_ty(prelude, string(), Ty::UnknownTop)?,
        ],
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: None,
    })
}

/// `std/random`, `std/stream` and `std/test`, as `runtime/std/random.ts`,
/// `runtime/std/stream.ts` and `runtime/std/test.ts` declare them (G895).
/// `random.Rng` and `stream.Stream<T>` are named stdlib object types, so
/// each is refused against a primitive (G770); the checker models neither
/// one's members. `test.property`'s sample count may be left out.
pub(crate) fn generator_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let t = || Ty::Param {
        name: Ident::from("T"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let stream_of = |elem: Ty| Ty::App {
        base: Arc::new(stdlib_named("stream", "Stream")),
        args: vec![elem],
    };
    let (params, ret): (Vec<FnParam>, Ty) = match (module_key, field) {
        ("std/random", "seeded") => (vec![required(Ty::Prim(Primitive::Number))], stdlib_named("random", "Rng")),
        ("std/stream", "ints") => (Vec::new(), stream_of(Ty::Prim(Primitive::Number))),
        ("std/stream", "bools") => (Vec::new(), stream_of(Ty::Prim(Primitive::Bool))),
        ("std/stream", "from") => (vec![required(array_ty(prelude, t())?)], stream_of(t())),
        ("std/test", "property") => (
            vec![
                required(Ty::Fn {
                    params: vec![required(t())],
                    return_ty: Arc::new(Ty::Prim(Primitive::Bool)),
                    is_async: false,
                    type_params: None,
                }),
                required(stream_of(t())),
                optional(Ty::Prim(Primitive::Number)),
            ],
            result_ty(prelude, Ty::Prim(Primitive::Void), Ty::Prim(Primitive::String))?,
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// `std/taint`, as `runtime/std/taint.ts` declares it (G895): a value moves
/// into a `taint.Tainted<T>` and out through `sanitize`'s cleaner, or is
/// declared trusted by `trust_unchecked`, and each wrapper is read back by
/// its own function.
pub(crate) fn taint_fn_ty(module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/taint" {
        return None;
    }
    let t = || Ty::Param {
        name: Ident::from("T"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let wrapped = |name: &str| Ty::App {
        base: Arc::new(stdlib_named("taint", name)),
        args: vec![t()],
    };
    let (params, ret) = match field {
        "taint" => (vec![t()], wrapped("Tainted")),
        "trust_unchecked" => (vec![t()], wrapped("Trusted")),
        "sanitize" => (
            vec![
                wrapped("Tainted"),
                Ty::Fn {
                    params: vec![required(t())],
                    return_ty: Arc::new(t()),
                    is_async: false,
                    type_params: None,
                },
            ],
            wrapped("Trusted"),
        ),
        "expose" => (vec![wrapped("Trusted")], t()),
        "reveal_tainted" => (vec![wrapped("Tainted")], t()),
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The stdlib parameters that take "a function of either kind": one
/// function type, accepted as a sync function or as an `async` one with the
/// same parameters and return. Each entry is `(module, export, 0-based
/// position)`, and the row writes the sync form there.
///
/// The runtime declares such a parameter as a function returning `R |
/// Promise<R>`, which no Glyph function type spells: a Glyph function is one
/// kind or the other. The form exists only in these rows; a program cannot
/// write it. At a call the argument's own kind decides which form it is held
/// to: a lambda by how it is written, any other function value by its type.
/// Anything else is held to the sync form, so a non-function, a wrong
/// parameter and a wrong return are E0211 naming it.
///
/// Where the row writes an `Array` of that function type, the form is on
/// the elements: each element of a written array is held to the form of its
/// own kind, and any other array by its element type. The `std/task` joins
/// take their thunks this way (record 390).
///
/// The list is held by test to `http.listen`'s handler and the thunks of the
/// five `std/task` joins (G895), and `scripts/check_stdlib_signatures.py`
/// reads it to compare each position with the runtime's declaration.
pub(crate) const EITHER_KIND_PARAMS: &[(&str, &str, usize)] = &[
    ("std/http", "listen", 2),
    ("std/task", "all", 0),
    ("std/task", "all_settled", 0),
    ("std/task", "pool", 1),
    ("std/task", "pool_settled", 1),
    ("std/task", "race", 0),
];

/// The stdlib parameters whose type parameter takes only a function: any
/// function, of any arity, either kind and any return, and nothing else
/// (records 391 and 392). The row writes a bare type parameter there
/// (`fn<F>(Duration, F) -> F`), and the checker refuses an argument that is
/// not a function with E0211 naming "a function". The result is not `F`
/// itself: it has the argument's parameters with its return replaced by a
/// sync `void`, which the checker computes at each call
/// (`function_value_result`), and the row is published as `fn(Duration, F)
/// -> F with return void` (`stdlib_signature_text`). It stands for the
/// runtime's variadic generic (`f: (...args: A) => void` answering
/// `(...args: A) => void`), which Glyph cannot write.
///
/// The list is held by test to `time.debounce`'s function, and
/// `scripts/check_stdlib_signatures.py` reads it to compare the position
/// with the runtime as that variadic generic.
pub(crate) const FUNCTION_VALUE_PARAMS: &[(&str, &str, usize)] = &[("std/time", "debounce", 1)];

/// Whether parameter `index` of `module_key::field` takes only a function
/// (`FUNCTION_VALUE_PARAMS`).
pub(crate) fn function_value_param(module_key: &str, field: &str, index: usize) -> bool {
    let module_key = crate::ty::stdlib_function_module(module_key, field);
    FUNCTION_VALUE_PARAMS.iter().any(|(m, f, i)| *m == module_key && *f == field && *i == index)
}

/// The result a call to a function in `FUNCTION_VALUE_PARAMS` answers for the
/// function value `f`: `f`'s parameters, with its return replaced by `void`,
/// and sync whatever `f`'s kind (record 392). The runtime's debounced
/// function runs `f` later and itself returns nothing.
pub(crate) fn function_value_result(f: &Ty) -> Option<Ty> {
    let Ty::Fn { params, type_params, .. } = f else {
        return None;
    };
    Some(Ty::Fn {
        params: params.clone(),
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: type_params.clone(),
    })
}

/// A stdlib row as it is published, in `glyph llms --json`, `glyph_exports`
/// and `glyph_symbol`: the type as the checker displays it, and for a
/// function in `FUNCTION_VALUE_PARAMS`, whose result is the argument with its
/// return replaced by `void` (record 392), that rule written after it, `fn(
/// time.Duration, F) -> F with return void`. No Glyph type spells it.
pub fn stdlib_signature_text(module_key: &str, field: &str, ty: &Ty) -> String {
    let shown = crate::display_ty(ty);
    let module_key = crate::ty::stdlib_function_module(module_key, field);
    match FUNCTION_VALUE_PARAMS.iter().any(|(m, f, _)| *m == module_key && *f == field) {
        true => format!("{shown} with return void"),
        false => shown,
    }
}

/// Whether parameter `index` of `module_key::field` takes a function of
/// either kind (`EITHER_KIND_PARAMS`).
pub(crate) fn either_kind_param(module_key: &str, field: &str, index: usize) -> bool {
    let module_key = crate::ty::stdlib_function_module(module_key, field);
    EITHER_KIND_PARAMS.iter().any(|(m, f, i)| *m == module_key && *f == field && *i == index)
}

/// A sync `fn(...) -> void`: a callback its caller starts and never waits
/// for, as a socket event handler or a timer is. An `async fn` given to one
/// is E0211 (D40, as amended for 0.1.159).
fn sync_void(params: Vec<Ty>) -> Ty {
    Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: None,
    }
}

/// The event registrations of `std/net` and `std/websocket`: each takes the
/// socket or server and a handler, a sync `void` slot, and returns nothing.
/// Read off `runtime/std/net.ts` and `runtime/std/websocket.ts`.
///
/// Modeled for the handler. An `async fn` handler was accepted here and by
/// `tsc`, and each event then started work nothing awaited, whose failure
/// was lost; the handler's type is what lets the checker refuse it. The
/// socket is the module's own `Socket`, as the runtime declares it (G895).
pub(crate) fn socket_event_fn_ty(module_key: &str, field: &str) -> Option<Ty> {
    let net_socket = || stdlib_named("net", "Socket");
    let ws_socket = || stdlib_named("websocket", "Socket");
    let string = || Ty::Prim(Primitive::String);
    let bytes = || stdlib_named("bytes", "Bytes");
    let (target, handler) = match (module_key, field) {
        ("std/net", "on_stop") => (stdlib_named("net", "Server"), vec![]),
        ("std/net", "on_server_error") => (
            stdlib_named("net", "Server"),
            vec![stdlib_named("net", "ServerError")],
        ),
        ("std/net", "on_connect" | "on_close") => (net_socket(), vec![]),
        ("std/net", "on_text" | "on_error") => (net_socket(), vec![string()]),
        ("std/net", "on_data") => (net_socket(), vec![bytes()]),
        ("std/websocket", "on_open" | "on_error") => (ws_socket(), vec![]),
        ("std/websocket", "on_message") => (ws_socket(), vec![string()]),
        ("std/websocket", "on_binary") => (ws_socket(), vec![bytes()]),
        ("std/websocket", "on_close") => {
            (ws_socket(), vec![Ty::Prim(Primitive::Number), string()])
        }
        ("std/websocket", "on_stop") => (stdlib_named("websocket", "Server"), vec![]),
        _ => return None,
    };
    Some(Ty::Fn {
        params: vec![required(target), required(sync_void(handler))],
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: None,
    })
}

/// The server half of `std/http` that does not return a `Result`, as
/// `runtime/std/http.ts` declares it (G895): the response builders and the
/// readers of a `Request`.
///
/// The builders are modeled so a handler's `Ok(http.html(...))` is checked
/// against its declared `Result<Response, string>` here, rather than only by
/// `tsc`. `header` and `query_param` answer an `Option<string>`, which gives
/// the caller a `match` the exhaustiveness checker understands, so a missing
/// header can't be read as if it were present. `segments` is an
/// `Array<string>` so a router's array-pattern match (`["tasks", id]`) binds
/// `id` as a `string`.
pub(crate) fn http_server_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/http" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let status = || Ty::Prim(Primitive::Number);
    let request = || stdlib_named("http", "Request");
    let response = || stdlib_named("fetch", "Response");
    let (params, ret): (Vec<Ty>, Ty) = match field {
        "json" => (vec![status(), Ty::Unknown], response()),
        "text" | "redirect" => (vec![status(), string()], response()),
        // A page is an `html.Html`, built by `std/html`, which escapes the
        // text it is given (G410): a `string` here is E0211, as it is to `tsc`.
        "html" => (vec![status(), stdlib_named("html", "Html")], response()),
        "with_header" => (vec![response(), string(), string()], response()),
        "query" | "form" => (vec![request()], record_ty(prelude, string(), string())?),
        "path" | "raw" => (vec![request()], string()),
        "segments" => (vec![request()], array_ty(prelude, string())?),
        "header" | "query_param" => (vec![request(), string()], option_ty(prelude, string())?),
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The `std/net` and `std/websocket` calls on a socket or a server that are
/// not event registrations, as `runtime/std/net.ts` and
/// `runtime/std/websocket.ts` declare them (G895). Each module's `Socket` and
/// `Server` is its own type: a `net.Socket` is not a `websocket.Socket`.
pub(crate) fn socket_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let string = || Ty::Prim(Primitive::String);
    let number = || Ty::Prim(Primitive::Number);
    let bool_ = || Ty::Prim(Primitive::Bool);
    let void = || Ty::Prim(Primitive::Void);
    let bytes = || stdlib_named("bytes", "Bytes");
    let (params, ret): (Vec<Ty>, Ty) = match module_key {
        "std/net" => {
            let socket = || stdlib_named("net", "Socket");
            let server = || stdlib_named("net", "Server");
            match field {
                "connect" => (vec![string(), number()], socket()),
                "send" => (vec![socket(), string()], void()),
                "send_bytes" => (vec![socket(), bytes()], void()),
                "close" | "destroy" => (vec![socket()], void()),
                "no_delay" => (vec![socket(), bool_()], void()),
                "peer_address" => (vec![socket()], option_ty(prelude, string())?),
                // A port is whole (G947).
                "peer_port" => (vec![socket()], option_ty(prelude, Ty::Prim(Primitive::Int))?),
                "stop" => (vec![server()], void()),
                "port" => (vec![server()], Ty::Prim(Primitive::Int)),
                _ => return None,
            }
        }
        "std/websocket" => {
            let socket = || stdlib_named("websocket", "Socket");
            let server = || stdlib_named("websocket", "Server");
            match field {
                "connect" => (vec![string()], socket()),
                "connect_with" => (vec![string(), array_ty(prelude, string())?], socket()),
                "protocol" => (vec![socket()], string()),
                "send" => (vec![socket(), string()], bool_()),
                "send_bytes" => (vec![socket(), bytes()], bool_()),
                "close" => (vec![socket()], void()),
                "is_open" => (vec![socket()], bool_()),
                "stop" => (vec![server()], void()),
                "port" => (vec![server()], Ty::Prim(Primitive::Int)),
                _ => return None,
            }
        }
        _ => return None,
    };
    let mut params: Vec<FnParam> = params.into_iter().map(required).collect();
    // `websocket.close(socket, code?, reason?)` (G954): the code is whole,
    // 1000 when left out, and the reason is text.
    if (module_key, field) == ("std/websocket", "close") {
        params.push(optional(Ty::Prim(Primitive::Int)));
        params.push(optional(string()));
    }
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The `std/url` functions that do not return a `Result`, as
/// `runtime/std/url.ts` declares them (G895).
pub(crate) fn url_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/url" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let param = || stdlib_named("url", "Param");
    let (params, ret): (Vec<Ty>, Ty) = match field {
        "format" => (vec![stdlib_named("url", "Url")], string()),
        "query_params" => (vec![string()], array_ty(prelude, param())?),
        "query_param" => (vec![string(), string()], option_ty(prelude, string())?),
        "to_query" => (vec![array_ty(prelude, param())?], string()),
        "encode_component" => (vec![string()], string()),
        _ => return None,
    };
    Some(Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

pub(crate) fn timers_fn_ty(module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/timers" {
        return None;
    }
    let n = || Ty::Prim(Primitive::Number);
    let timer = || stdlib_named("timers", "Timer");
    let handler = || Ty::Fn {
        params: Vec::new(),
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: None,
    };
    match field {
        "after" | "every" => Some(Ty::Fn {
            params: vec![required(n()), required(handler())],
            return_ty: Arc::new(timer()),
            is_async: false,
            type_params: None,
        }),
        "cancel" => Some(Ty::Fn {
            params: vec![required(timer())],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: None,
        }),
        "unref" => Some(Ty::Fn {
            params: vec![required(timer())],
            return_ty: Arc::new(timer()),
            is_async: false,
            type_params: None,
        }),
        "sleep" => Some(Ty::Fn {
            params: vec![required(n())],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: true,
            type_params: None,
        }),
        _ => None,
    }
}

/// The signature of a `std/dom`, `std/storage` or `std/console` export: the
/// three host modules a browser program reaches its page through (G254).
///
/// Three modules because they are three host profiles with two failure models.
/// A page either has a document or it does not, so `std/dom` returns plain
/// values and throws, naming the function, where there is none. Storage fails
/// per call in an ordinary browser (a full quota, site data blocked), so
/// `storage.get` is an `Option` and `storage.set` a `Result` whose error kind
/// is a string-literal union a `match` covers exhaustively. A console never
/// fails.
///
/// `dom.Element` is opaque: modeled, with an empty field set, so a member read
/// is E0210 and the value can only be handed to a library or back here.
pub(crate) fn host_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let string = || Ty::Prim(Primitive::String);
    let void = || Ty::Prim(Primitive::Void);
    let (params, ret): (Vec<FnParam>, Ty) = match (module_key, field) {
        ("std/dom", "title") => (Vec::new(), string()),
        ("std/dom", "set_title") => (vec![required(string())], void()),
        ("std/dom", "element_by_id") => (
            vec![required(string())],
            option_ty(prelude, stdlib_named("dom", "Element"))?,
        ),
        ("std/dom", "location") => (Vec::new(), stdlib_named("url", "Url")),
        ("std/storage", "get") => (vec![required(string())], option_ty(prelude, string())?),
        ("std/storage", "set") => (
            vec![required(string()), required(string())],
            result_ty(prelude, void(), stdlib_named("storage", "StorageError"))?,
        ),
        ("std/storage", "remove") => (vec![required(string())], void()),
        ("std/console", "log" | "warn" | "error") => (vec![required(string())], void()),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/sqlite` export (G387, D52).
///
/// `open` hands back the modeled `sqlite.Db`, so every call made through the
/// handle has a signature and its `sql` argument is held to a constant. Left
/// `Unknown`, `let db = sqlite.open(path)` would have checked nothing that
/// followed it. `from_trusted` is the one way to run text built at run time:
/// it takes a `taint.Trusted<string>`, which only `taint.sanitize` and
/// `taint.trust_unchecked` produce, so every such query is one grep away. A
/// plain `string` there is E0211, which is what `tsc` says about it too.
pub(crate) fn sqlite_fn_ty(module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/sqlite" {
        return None;
    }
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        "open" => (
            vec![required(Ty::Prim(Primitive::String))],
            stdlib_named("sqlite", "Db"),
        ),
        "from_trusted" => (
            vec![required(Ty::App {
                base: Arc::new(stdlib_named("taint", "Trusted")),
                args: vec![Ty::Prim(Primitive::String)],
            })],
            stdlib_named("sqlite", "Sql"),
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The constructors of the three stdlib state holders, and `set.unique` (G423).
///
/// Each hands back the generic stdlib type its module declares, so the value
/// a program holds has a member table: `seen.add(5)` on a `set.Set<string>` is
/// E0211 here rather than a `tsc` TS2345 on a full build only. `T` is the
/// written type argument (`set.create<string>()`), else what the argument
/// binds, a fresh literal widened the way `tsc` widens it (`store.create(0)`
/// is a `store.Store<number>`), else undecided: `set.create()` with neither
/// is a `set.Set<?>`, which refuses nothing about its members' arguments.
pub(crate) fn state_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    let t = || Ty::Param {
        name: Ident::from("T"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let of = |module: &str, name: &str| Ty::App {
        base: Arc::new(stdlib_named(module, name)),
        args: vec![t()],
    };
    let (params, ret): (Vec<FnParam>, Ty) = match (module_key, field) {
        ("std/set", "create") => (vec![optional(array_ty(prelude, t())?)], of("set", "Set")),
        ("std/set", "unique") => (vec![required(array_ty(prelude, t())?)], array_ty(prelude, t())?),
        ("std/store", "create") => (vec![required(t())], of("store", "Store")),
        ("std/collections", "deque") => (
            vec![optional(array_ty(prelude, t())?)],
            of("collections", "Deque"),
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/io` function: the process's own streams.
///
/// The whole module was unmodeled, so `io.println(42)` was silent under
/// `glyph check --no-tsc` and `io.read_line()` was `Unknown` rather than the
/// `Option<string>` it is. That second one is the one that matters: an
/// `Unknown` scrutinee skips D9 exhaustiveness, so a `match` over the end of
/// input with no `None` arm built clean and threw when stdin closed.
///
/// `inspect` and `render` take `unknown` because they render anything, the
/// same way `string.from` does.
pub(crate) fn io_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/io" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        "println" | "eprintln" | "print" | "eprint" => {
            (vec![required(string())], Ty::Prim(Primitive::Void))
        }
        "is_terminal" | "stdin_is_terminal" => (Vec::new(), Ty::Prim(Primitive::Bool)),
        "read_line" => (Vec::new(), option_ty(prelude, string())?),
        "read_to_string" => (Vec::new(), string()),
        "inspect" => (vec![required(Ty::Unknown)], Ty::Prim(Primitive::Void)),
        "render" => (vec![required(Ty::Unknown)], string()),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The stdlib type parameters that carry a bound, as (module, function,
/// parameter, bound). Only the table writes one: a program cannot spell a
/// bounded parameter on a stdlib row, and the spec gains no syntax for it
/// (record 434 section 4).
///
/// A call binds the parameter from its arguments and holds the binding to
/// the bound, as it holds a declared `fn f<T: Named>`'s. The runtime's
/// TypeScript stays the plain function at the bound (`(a: number, b: number)
/// => number`), and `int` lowers to `number`, so the emitted code is the same
/// whichever way the parameter binds; `check_stdlib_signatures.py` compares
/// the row with the parameter replaced by its bound.
pub const BOUNDED_PARAMS: &[(&str, &str, &str, Primitive)] = &[
    ("std/math", "abs", "N", Primitive::Number),
    ("std/math", "min", "N", Primitive::Number),
    ("std/math", "max", "N", Primitive::Number),
];

/// The bounded parameter of `module_key::field` (`BOUNDED_PARAMS`).
fn bounded_param(module_key: &str, field: &str) -> Option<&'static str> {
    BOUNDED_PARAMS.iter().find(|(m, f, _, _)| *m == module_key && *f == field).map(|(_, _, p, _)| *p)
}

/// The bounds a stdlib row writes on its type parameters, read the way a
/// declaration's are (`DeclBounds`). `None` for a row with no bounded
/// parameter, which keeps every other stdlib parameter unbounded as before.
pub fn stdlib_bounds(module_key: &str, field: &str) -> Option<crate::ty::DeclBounds> {
    let rows: Vec<_> = BOUNDED_PARAMS.iter().filter(|(m, f, _, _)| *m == module_key && *f == field).collect();
    if rows.is_empty() {
        return None;
    }
    Some(crate::ty::DeclBounds {
        generics: rows.iter().map(|(_, _, p, _)| Ident::from(*p)).collect(),
        bounds: rows.iter().map(|(_, _, p, b)| (Ident::from(*p), Some(Ty::Prim(*b)))).collect(),
    })
}

/// The signature of a `std/math` export.
///
/// Two of them are not functions. `math.PI` and `math.E` are `number`
/// constants, and this table answers a type for any member of a `std/`
/// namespace rather than only for a call, so they get one: a `math.PI` read
/// into an `int` slot is now judged here instead of by `tsc`.
///
/// `abs`, `min` and `max` are `fn<N: number>`: an `int` in is an `int` out,
/// and a call mixing `int` and `number` binds `N` to `number` (record 434
/// section 4). The bound is in `BOUNDED_PARAMS`, so `math.max("a", "b")` is
/// refused without `tsc`.
pub(crate) fn math_fn_ty(module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/math" {
        return None;
    }
    let n = || Ty::Prim(Primitive::Number);
    if let Some(bounded) = bounded_param(module_key, field) {
        let arity = match field {
            "abs" => 1,
            _ => 2,
        };
        let p = || Ty::Param {
            name: Ident::from(bounded),
            owner: ParamOwner::std_callable(module_key, field),
        };
        return Some(Ty::Fn {
            params: (0..arity).map(|_| required(p())).collect(),
            return_ty: Arc::new(p()),
            is_async: false,
            type_params: None,
        });
    }
    let arity = match field {
        "PI" | "E" => return Some(n()),
        "floor" | "ceil" | "round" | "trunc" | "sqrt" | "sign" => 1,
        "pow" | "imul" => 2,
        "clamp" => 3,
        _ => return None,
    };
    // `imul` answers a 32-bit integer for any argument, `NaN` included, so it
    // is `int` (G947, record 433). The roundings and `sign` stay `number`
    // (D31): a `NaN` or an infinite argument comes back unchanged.
    let ret = match field {
        "imul" => Ty::Prim(Primitive::Int),
        _ => n(),
    };
    Some(Ty::Fn {
        params: (0..arity).map(|_| required(n())).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/bigint` export (G571, D38): the two conversions
/// between `number` and `bigint`.
///
/// Both return a `Result` because each direction has inputs JavaScript gets
/// wrong. `BigInt(1.5)` throws a RangeError, and so do `NaN` and the two
/// infinities, so `from_number` answers `Err` for anything that is not a whole
/// number. `Number(b)` does not throw past `Number.MAX_SAFE_INTEGER`: it
/// silently rounds to the nearest float, so `to_number` answers `Err` there
/// rather than a value that is no longer the one it was given.
pub(crate) fn bigint_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/bigint" {
        return None;
    }
    let number = || Ty::Prim(Primitive::Number);
    let big = || Ty::Prim(Primitive::BigInt);
    let string = || Ty::Prim(Primitive::String);
    let (param, ret) = match field {
        "from_number" => (number(), result_ty(prelude, big(), string())?),
        "to_number" => (big(), result_ty(prelude, number(), string())?),
        _ => return None,
    };
    Some(Ty::Fn {
        params: vec![required(param)],
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/path` function. Every one of them is string in,
/// string out, except `join`, which takes the segments as an array,
/// `is_absolute`, which answers a `bool`, and `within`, which answers a
/// `Result` with a `path.PathError`.
pub(crate) fn path_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/path" {
        return None;
    }
    let string = || Ty::Prim(Primitive::String);
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        // The one that is not a varargs call: the segments arrive as one
        // array, so `path.join(dir, name)` is an arity error and not a
        // silently dropped second argument. The segments are strings, as the
        // runtime declares them (G895).
        "join" => (vec![required(array_ty(prelude, string())?)], string()),
        "dirname" | "basename" | "extname" | "normalize" => {
            (vec![required(string())], string())
        }
        "is_absolute" => (vec![required(string())], Ty::Prim(Primitive::Bool)),
        "relative" => (vec![required(string()), required(string())], string()),
        // G949: the joined path under the root, or why the name leaves it.
        "within" => (
            vec![required(string()), required(string())],
            result_ty(prelude, string(), stdlib_named("path", "PathError"))?,
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of every `std/array` function, with a type in every position.
///
/// The element type travels as a `Ty::Param("T")`: `collect_type_param_bindings`
/// binds it from the argument (`Array<string>` against `Array<T>` gives `T =
/// string`) and `substitute_type_params` rewrites the return, so
/// `array.filter(names, is_short)` is an `Array<string>` with no new
/// machinery. An `Unknown` argument leaves `T` unbound, which still leaves the
/// return an `Array`, enough for the `for` lowering.
///
/// `T` used to sit only on the parameters the *return* needed, so `len`,
/// `contains` and `index_of` did not even know their receiver was an array:
/// `array.len("not an array")` passed `glyph check --no-tsc` while `tsc`
/// rejected it. Every receiver is an `Array<T>` now, and `concat`'s second
/// argument is an array of the same `T`.
///
/// The *searched-for* or *appended* value in `push`, `contains` and
/// `index_of` is a `T` too, as the TypeScript declares it (G895). It was left
/// `unknown` while `collect_type_param_bindings` pinned a name to its first
/// candidate, which made `array.contains(["a", "b"], s)` an error against
/// `"a" | "b"` for a plain `string`. The unifier now lets a `string` replace a
/// literal union bound first, as `tsc` joins them, so that call is accepted
/// and `array.contains(names, 1)` is E0211 where `tsc` says TS2345.
///
/// `map`, `flat_map`, and `zip` carry a *second* parameter `U`, which comes
/// from the callback's return rather than from any argument's own type.
/// `collect_type_param_bindings` walks into `Ty::Fn` on both sides, so
/// `array.map(names, dup)` binds `T = string` from parameter 0 and `U =
/// string` from the callback's return. `zip` carries a third, `R`: its two
/// arrays have unrelated element types and its callback's return is neither.
///
/// Writing the callback as a *synchronous* `fn(T) -> U` is the point of
/// modeling them, not a limitation of it. D40 holds `fn` and `async fn`
/// apart, and `xs.map(async_f)` is an `Array<Promise<U>>` in JavaScript, so
/// an unmodeled `map` let `array.map(xs, some_async_fn)` compile clean, pass
/// `tsc --strict`, and print `[object Promise]` — the result was `Unknown`
/// and `string.from` takes an `unknown`. That silent green is what an
/// unmodeled signature bought, and it is G99.
///
/// This paragraph described those three arms as present for eight releases
/// while none of them existed, which is how the gap survived: whoever
/// checked read the comment and stopped. If you remove an arm, remove its
/// sentence in the same edit.
///
/// The async spelling is `std/task`: map to an `Array<async fn() -> T>` and
/// hand it to `task.all`, which is the example D40 itself uses.
pub(crate) fn array_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/array" {
        return None;
    }
    let elem = || Ty::Param {
        name: Ident::from("T"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let xs = array_ty(prelude, elem())?;
    let of = |ty: Ty| FnParam {
        name: None,
        owned: false,
        ty,
        optional: false,
    };
    // A trailing argument the caller may omit. Modeling these is what lets
    // the six stdlib functions that take one be modeled at all (G39).
    #[allow(unused)]
    let opt = |ty: Ty| FnParam {
        name: None,
        owned: false,
        ty,
        optional: true,
    };
    // `fn(T) -> bool`, the shape `filter`, `find`, and `any` all take.
    let pred = || Ty::Fn {
        params: vec![FnParam {
            name: None,
            owned: false,
            ty: elem(),
            optional: false,
        }],
        return_ty: Arc::new(Ty::Prim(Primitive::Bool)),
        is_async: false,
        type_params: None,
    };
    // `U`, the callback's own return type, for the three functions whose
    // result element differs from their input's.
    let out = || Ty::Param {
        name: Ident::from("U"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    // `fn(T) -> U`. Synchronous on purpose: see the note above about what an
    // `async fn` passed here used to do.
    let mapper = |from: Ty, to: Ty| Ty::Fn {
        params: vec![FnParam {
            name: None,
            owned: false,
            ty: from,
            optional: false,
        }],
        return_ty: Arc::new(to),
        is_async: false,
        type_params: None,
    };
    let ys = array_ty(prelude, out())?;
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        // A length and an index are whole, so both are `int` (G947).
        "len" => (vec![of(xs)], Ty::Prim(Primitive::Int)),
        // The three the comment above has described as modeled since before
        // 0.1.72 while none of them was. An `async fn` callback is now
        // rejected at the argument instead of producing an `Array<Promise<U>>`
        // that `string.from` renders as `[object Promise]` (G99).
        "map" => (vec![of(xs.clone()), of(mapper(elem(), out()))], ys),
        "flat_map" => (
            vec![of(xs.clone()), of(mapper(elem(), ys.clone()))],
            ys,
        ),
        "any" => (vec![of(xs.clone()), of(pred())], Ty::Prim(Primitive::Bool)),
        // `any`'s pair (record 274): `true` on `[]`, stops at the first false.
        "all" => (vec![of(xs.clone()), of(pred())], Ty::Prim(Primitive::Bool)),
        // The searched-for value is the element type, as the runtime
        // declares it (G895): see the note above `array_fn_ty`.
        "contains" => (vec![of(xs), of(elem())], Ty::Prim(Primitive::Bool)),
        "index_of" => (
            vec![of(xs), of(elem())],
            option_ty(prelude, Ty::Prim(Primitive::Int))?,
        ),
        "reverse" => (vec![of(xs.clone())], xs),
        // `push` appends one element, so its second parameter is the element
        // type.
        "push" => (vec![of(xs.clone()), of(elem())], xs),
        // `concat` joins two arrays of one element type, as the runtime's
        // `concat<T>(a: ReadonlyArray<T>, b: ReadonlyArray<T>)` does (G307,
        // D92). `T` binds from the first argument and the second is compared
        // against it, so `array.concat([1, 2], ["a"])` is E0211 where `tsc`
        // says TS2322. Two candidates `tsc` would join are not refused: a
        // `string` replaces a literal union bound first
        // (`collect_type_param_bindings`), and an `int` is already a `number`
        // to this checker, so `array.concat(ints, nums)` is an
        // `Array<number>` in either order.
        "concat" => (vec![of(xs.clone()), of(xs.clone())], xs),
        "filter" => (vec![of(xs.clone()), of(pred())], xs),
        "sort" => (
            vec![
                of(xs.clone()),
                of(Ty::Fn {
                    params: vec![of(elem()), of(elem())],
                    return_ty: Arc::new(Ty::Prim(Primitive::Number)),
                    is_async: false,
                    type_params: None,
                }),
            ],
            xs,
        ),
        "find" | "find_last" => (
            vec![of(xs.clone()), of(pred())],
            option_ty(prelude, elem())?,
        ),
        // `get(xs, i) -> Option<T>`: the element type rides on parameter 0
        // the same way `find`'s does, so the `Some(x)` binding of a match
        // over it carries a real type instead of `Unknown`.
        // The trailing-optional member of `std/array`, modelable now that the
        // arity check understands a minimum and a maximum (G39).
        "slice" => {
            return Some(Ty::Fn {
                params: vec![
                    of(xs.clone()),
                    required(Ty::Prim(Primitive::Number)),
                    optional(Ty::Prim(Primitive::Number)),
                ],
                return_ty: Arc::new(xs),
                is_async: false,
                type_params: None,
            })
        }
        "get" => (
            vec![of(xs.clone()), of(Ty::Prim(Primitive::Number))],
            option_ty(prelude, elem())?,
        ),
        "fold" => {
            let acc = Ty::Param {
                name: Ident::from("A"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            (
                vec![
                    of(xs.clone()),
                    of(acc.clone()),
                    of(Ty::Fn {
                        params: vec![of(acc.clone()), of(elem())],
                        return_ty: Arc::new(acc.clone()),
                        is_async: false,
                        type_params: None,
                    }),
                ],
                acc,
            )
        }
        // The two early-exit folds (G101). `fold_while` adds a stop test
        // over the accumulator; modeling it as `fn(A) -> bool` is what
        // makes a `done` that returns a number E0211 here rather than a
        // fold that stops after the first non-zero accumulator at run
        // time. `try_fold`'s step returns the prelude `Result<A, E>`, and
        // `E` is bound from the callback's declared return the way `map`
        // binds `U`, so the call is a `Result` the exhaustiveness checker
        // holds to an `Err` arm and the `?` operator accepts. There is no
        // `Step<A>` type: a generic stdlib union would be the first of its
        // kind and a `match` over it would go unchecked today.
        "fold_while" => {
            let acc = Ty::Param {
                name: Ident::from("A"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            (
                vec![
                    of(xs.clone()),
                    of(acc.clone()),
                    of(Ty::Fn {
                        params: vec![of(acc.clone()), of(elem())],
                        return_ty: Arc::new(acc.clone()),
                        is_async: false,
                        type_params: None,
                    }),
                    of(mapper(acc.clone(), Ty::Prim(Primitive::Bool))),
                ],
                acc,
            )
        }
        "try_fold" => {
            let acc = Ty::Param {
                name: Ident::from("A"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            let err = Ty::Param {
                name: Ident::from("E"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            let step = result_ty(prelude, acc.clone(), err.clone())?;
            (
                vec![
                    of(xs.clone()),
                    of(acc.clone()),
                    of(Ty::Fn {
                        params: vec![of(acc.clone()), of(elem())],
                        return_ty: Arc::new(step),
                        is_async: false,
                        type_params: None,
                    }),
                ],
                result_ty(prelude, acc, err)?,
            )
        }
        // The five reductions (G100). `max`/`min`/`max_by`/`min_by` are
        // `Option`-returning because an empty array has no maximum, so
        // modeling them is what turns the empty case into a `None` arm the
        // exhaustiveness checker requires instead of something the caller
        // can forget. `sum` is a plain `number`: the sum of no numbers is 0.
        //
        // `max_by`/`min_by` take the element type from parameter 0 the way
        // `find` does, so the `Some(x)` binding is the array's element and
        // not `Unknown`, and the key callback is a synchronous `fn(T) ->
        // number` for the same reason `map`'s is (see the note above).
        "sum" => (
            vec![of(array_ty(prelude, Ty::Prim(Primitive::Number))?)],
            Ty::Prim(Primitive::Number),
        ),
        "max" | "min" => (
            vec![of(array_ty(prelude, Ty::Prim(Primitive::Number))?)],
            option_ty(prelude, Ty::Prim(Primitive::Number))?,
        ),
        "max_by" | "min_by" => (
            vec![
                of(xs.clone()),
                of(mapper(elem(), Ty::Prim(Primitive::Number))),
            ],
            option_ty(prelude, elem())?,
        ),
        // `zip` walks two arrays of unrelated element types and combines them
        // pairwise, so it carries three parameters where `map` carries two:
        // `T` and `U` come from the two arrays and `R` from the callback's
        // return. It stops at the shorter of the two, which is why there is no
        // failure to model. Synchronous callback, for the reason `map`'s is.
        "zip" => {
            let second = || Ty::Param {
                name: Ident::from("U"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            let combined = || Ty::Param {
                name: Ident::from("R"),
                owner: ParamOwner::std_callable(module_key, field),
            };
            (
                vec![
                    of(xs),
                    of(array_ty(prelude, second())?),
                    of(Ty::Fn {
                        params: vec![of(elem()), of(second())],
                        return_ty: Arc::new(combined()),
                        is_async: false,
                        type_params: None,
                    }),
                ],
                array_ty(prelude, combined())?,
            )
        }
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a `std/fs` function, with a type in every position.
///
/// The first module modeled all the way down rather than to its arity and its
/// return. What the parameter types buy is the case this file existed without
/// answering: `fs.read_text(42)` type-checked, because the row said one
/// argument and said nothing about what it was, and only `tsc` on the emitted
/// TypeScript rejected it. Under `glyph check --no-tsc` it was silent, and the
/// `--no-tsc` answer is the one an editor and an agent read.
///
/// Every path is a `string`, every reader is the opaque `fs.LineReader` that
/// `open_lines` hands back, and `write_bytes` takes the `bytes.Bytes` that
/// `std/bytes` builds. The types are read off `runtime/std/fs.ts`, which is
/// what `tsc` reads too, so a call this refuses is a call `tsc` refuses and
/// the two cannot disagree about which programs are legal.
///
/// `exists`, `is_dir` and `close_lines` are here for the first time. None of
/// them returns a `Result`, which is why the arity-and-return table had no
/// room for them: it could only describe a function whose return was
/// `Result<T, E>`. `exists` and `is_dir` answer `bool` and `close_lines`
/// answers nothing.
pub(crate) fn fs_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/fs" {
        return None;
    }
    let path = || Ty::Prim(Primitive::String);
    let text = || Ty::Prim(Primitive::String);
    let reader = || stdlib_named("fs", "LineReader");
    let raw = || stdlib_named("bytes", "Bytes");
    let nothing = || Ty::Prim(Primitive::Void);
    // Every failure in this module is an `fs.FsError`, whose `kind` is the
    // `fs.ErrorKind` union a caller matches on.
    let fallible = |params: Vec<FnParam>, ok: Ty| -> Option<Ty> {
        Some(Ty::Fn {
            params,
            return_ty: Arc::new(result_ty(prelude, ok, stdlib_named("fs", "FsError"))?),
            is_async: false,
            type_params: None,
        })
    };
    let plain = |params: Vec<FnParam>, ret: Ty| {
        Some(Ty::Fn {
            params,
            return_ty: Arc::new(ret),
            is_async: false,
            type_params: None,
        })
    };
    // G950: how a write opens its file, left out for the old behaviour.
    // `create` is `"always"` or `"exclusive"`, `follow_links` a `bool`.
    let options = || {
        optional(Ty::Record {
            fields: vec![
                RecordField {
                    name: Ident::from("create"),
                    ty: Ty::StringLiteralUnion(vec!["always".to_string(), "exclusive".to_string()]),
                    optional: true,
                },
                RecordField {
                    name: Ident::from("follow_links"),
                    ty: Ty::Prim(Primitive::Bool),
                    optional: true,
                },
            ],
        })
    };
    match field {
        "read_text" => fallible(vec![required(path())], text()),
        "write_text" | "append_text" => {
            fallible(vec![required(path()), required(text()), options()], nothing())
        }
        "read_bytes" => fallible(vec![required(path())], raw()),
        "write_bytes" | "append_bytes" => {
            fallible(vec![required(path()), required(raw()), options()], nothing())
        }
        "make_dir" | "remove" => fallible(vec![required(path())], nothing()),
        "read_dir" => fallible(
            vec![required(path())],
            array_ty(prelude, Ty::Prim(Primitive::String))?,
        ),
        "stat" => fallible(vec![required(path())], stdlib_named("fs", "FileInfo")),
        // G105. The reader is a handle, and `next_line` answers
        // `Result<Option<string>, FsError>` rather than `Option<string>`, so a
        // read error is a value the caller has to match on and not an end of
        // input.
        "open_lines" => fallible(vec![required(path())], reader()),
        "next_line" => fallible(
            vec![required(reader())],
            option_ty(prelude, Ty::Prim(Primitive::String))?,
        ),
        "close_lines" => plain(vec![required(reader())], nothing()),
        "exists" | "is_dir" => plain(vec![required(path())], Ty::Prim(Primitive::Bool)),
        // `ErrorKind` is the one export left. It is not a function: it is the
        // constant carrying the five payload-free variants, and a program
        // reaches them through `fs.ErrorKind.NotFound` in a match arm, which
        // the pattern path resolves without asking this table for a type.
        _ => None,
    }
}

/// The signature of a `std/record` function. All six are fixed-arity.
///
/// The value type travels as a `Ty::Param("V")` on parameter 0, the same
/// mechanism `stdlib_array_fn_ty` uses for `T`: the argument's
/// `Record<string, Array<string>>` binds `V = Array<string>`, so
/// `record.get(t, k)` is decidably an `Option<Array<string>>` and the
/// `Some(p)` binding of a `match` over it carries an element type. Without
/// that, a `for i, hop in p` reads an `Unknown` iterable and silently takes
/// the `Object.entries` lowering, binding `i` to the string `"0"`.
///
/// The key travels as `Ty::Param("K")` (G373). A `Record`'s key is invariant,
/// so a signature keyed by `string` would refuse every `Record<Tier, V>`
/// passed to it. The call site binds `K` from the record argument alone,
/// through aliases (`bind_record_key`), so a key argument is checked against
/// the record's key and never widens it: `record.set(r, "zzz", 9)` on a
/// `Record<Tier, int>` is refused at `"zzz"`, and `record.set(r, "a", 9)`
/// returns a `Record<Tier, int>`.
///
/// - `has` asks about any `string`, so its key stays `string`.
/// - `keys` answers `Array<K>`, except for a numeric key, where it answers
///   `Array<string>` because `Object.keys` yields strings; the call site makes
///   that substitution.
/// - `remove` on a key with a fixed member set is refused at the call site
///   (E0211): removing a member leaves a value that is no `Record<K, V>`.
/// - `set`'s stored value stays `unknown`, see the note on that row.
pub(crate) fn record_fn_ty(prelude: &Prelude, module_key: &str, field: &str) -> Option<Ty> {
    if module_key != "std/record" {
        return None;
    }
    let value = || Ty::Param {
        name: Ident::from("V"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let key_ty = || Ty::Param {
        name: Ident::from("K"),
        owner: ParamOwner::std_callable(module_key, field),
    };
    let rec = record_ty(prelude, key_ty(), value())?;
    let of = |ty: Ty| FnParam {
        name: None,
        owned: false,
        ty,
        optional: false,
    };
    // A trailing argument the caller may omit. Modeling these is what lets
    // the six stdlib functions that take one be modeled at all (G39).
    #[allow(unused)]
    let opt = |ty: Ty| FnParam {
        name: None,
        owned: false,
        ty,
        optional: true,
    };
    let key = || required(key_ty());
    let (params, ret): (Vec<FnParam>, Ty) = match field {
        "get" => (vec![of(rec), key()], option_ty(prelude, value())?),
        "has" => (
            vec![of(rec), required(Ty::Prim(Primitive::String))],
            Ty::Prim(Primitive::Bool),
        ),
        "keys" => (vec![of(rec)], array_ty(prelude, key_ty())?),
        "values" => (vec![of(rec)], array_ty(prelude, value())?),
        // The stored value is the map's `V`, as `runtime/std/record.ts`
        // declares it (G402, G895). A `string` replaces a literal union bound
        // from the map first, as `tsc` joins them, so a wider value is
        // accepted the way `tsc` accepts it.
        "set" => (vec![of(rec.clone()), key(), of(value())], rec),
        "remove" => (vec![of(rec.clone()), key()], rec),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a prelude function: one the program calls by its bare
/// name, with no import.
///
/// `runtime/glyph-prelude.d.ts` declares them, and `tsc` checks every call
/// against that declaration. Without a row here the name typed `Unknown`, so
/// `print(b)` with `b: bool` passed Glyph's checker and was TS2345 from `tsc`
/// (G303). The constructors (`Ok`, `Some`, ...) are not rows: each is generic
/// in its payload and is typed at the call by the constructor rules.
pub(crate) fn prelude_fn_ty(kind: PreludeKind) -> Option<Ty> {
    let (param, ret) = match kind {
        PreludeKind::Print => (Ty::Prim(Primitive::String), Ty::Prim(Primitive::Void)),
        PreludeKind::Assert => (Ty::Prim(Primitive::Bool), Ty::Prim(Primitive::Void)),
        // D105. Never declared to `tsc`: every use is E0273, so no program
        // holding one is emitted.
        PreludeKind::Todo => (Ty::Prim(Primitive::String), Ty::Never),
        _ => return None,
    };
    Some(Ty::Fn {
        params: vec![required(param)],
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// The signature of a member of a prelude namespace value, read as
/// `number.to_string(n)`, from the same declaration file as
/// [`prelude_fn_ty`] and for the same reason (G303). `par`'s members are
/// generic over promises and stay unmodeled.
pub(crate) fn prelude_member_ty(prelude: &Prelude, kind: PreludeKind, field: &str) -> Option<Ty> {
    let number = || Ty::Prim(Primitive::Number);
    let string = || Ty::Prim(Primitive::String);
    let (param, ret) = match (kind, field) {
        (PreludeKind::Number, "to_string") => (number(), string()),
        (PreludeKind::Number, "parse") => (string(), result_ty(prelude, number(), string())?),
        _ => return None,
    };
    Some(Ty::Fn {
        params: vec![required(param)],
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: None,
    })
}

/// Build `Result<ok, err>` as a prelude `App` the `?` checker recognizes
/// (`prelude_app` keys off the prelude `Result` symbol id). Returns `None`
/// only if the prelude somehow lacks `Result`, which never happens.
pub(crate) fn result_ty(prelude: &Prelude, ok: Ty, err: Ty) -> Option<Ty> {
    let result_id = prelude.lookup("Result")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(result_id.0),
            path: vec![Ident::from("Result")],
        }),
        args: vec![ok, err],
    })
}

/// Build `Option<inner>` as a prelude `App` the exhaustiveness checker
/// recognizes (it keys off the prelude `Option` symbol id). Mirrors
/// `stdlib_result_ty`.
pub(crate) fn option_ty(prelude: &Prelude, inner: Ty) -> Option<Ty> {
    let option_id = prelude.lookup("Option")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(option_id.0),
            path: vec![Ident::from("Option")],
        }),
        args: vec![inner],
    })
}

/// Build `Nullable<inner>` as a prelude `App` (D45). Mirrors
/// `stdlib_option_ty`, under `Nullable`'s own symbol, so the result is
/// decidably not an `Option`.
pub(crate) fn nullable_ty(prelude: &Prelude, inner: Ty) -> Option<Ty> {
    let nullable_id = prelude.lookup("Nullable")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(nullable_id.0),
            path: vec![Ident::from("Nullable")],
        }),
        args: vec![inner],
    })
}

/// Build `Array<inner>` as a prelude `App`. Mirrors `stdlib_option_ty`.
pub(crate) fn array_ty(prelude: &Prelude, inner: Ty) -> Option<Ty> {
    let array_id = prelude.lookup("Array")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(array_id.0),
            path: vec![Ident::from("Array")],
        }),
        args: vec![inner],
    })
}

/// Build `Record<key, value>` as a prelude `App`. Mirrors `stdlib_array_ty`.
pub(crate) fn record_ty(prelude: &Prelude, key: Ty, value: Ty) -> Option<Ty> {
    let record_id = prelude.lookup("Record")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(record_id.0),
            path: vec![Ident::from("Record")],
        }),
        args: vec![key, value],
    })
}

/// The prelude `Issue`, the element of every boundary parser's error.
///
/// Its path is `schema.Issue` in every module (G644, D95), not the bare name:
/// a module may declare its own `Issue`, and two `Ty::Named` are compared by
/// path, so the bare spelling would make the two one type in that module. The
/// qualified path is the address `std/schema` exports the type under, it is
/// the same in every module (so a type crossing a module edge keeps its
/// identity), and `ty_display` prints it as `Issue` unless the module binds a
/// name of its own (`crate::ty::IssueSpelling`).
pub(crate) fn prelude_issue_ty(prelude: &Prelude) -> Option<Ty> {
    let issue_id = prelude.lookup("Issue")?;
    Some(Ty::Named {
        symbol: SymbolRef(issue_id.0),
        path: crate::ty::prelude_issue_path(),
    })
}

/// Build `Array<Issue>`, the error every boundary parser reports: a
/// descriptor's `T.parse` and `json.parse` alike.
pub(crate) fn issues_ty(prelude: &Prelude) -> Option<Ty> {
    array_ty(prelude, prelude_issue_ty(prelude)?)
}

/// Whether `name` is an HTML tag: a key of TypeScript's
/// `HTMLElementTagNameMap`, which `html_elements.rs` holds (G600, D85).
pub(crate) fn is_html_tag(name: &str) -> bool {
    html_tag_interface(name).is_some()
}

/// The interface `HTMLElementTagNameMap` maps the tag `name` to
/// (`"input"` is an `HTMLInputElement`), or `None` for a name outside it.
pub(crate) fn html_tag_interface(name: &str) -> Option<&'static str> {
    let tags = crate::html_elements::HTML_TAGS;
    tags.binary_search_by(|(tag, _)| (*tag).cmp(name))
        .ok()
        .map(|i| tags[i].1)
}

/// Each `dom.HtmlElement<Tag>` written inside `ty`, as `(the tags, the
/// interfaces)` in TypeScript's spelling: `("\"h1\" | \"h2\"",
/// "HTMLHeadingElement")`. Hover names the interface, the type a `ref` is
/// judged by (G601), since the tag alone does not say which tags share it.
pub fn html_element_interfaces(ty: &Ty) -> Vec<(String, String)> {
    fn walk(ty: &Ty, out: &mut Vec<(String, String)>) {
        match ty {
            Ty::App { base, args } => {
                if let (Some(("dom", "HtmlElement")), [Ty::StringLiteralUnion(tags)]) =
                    (crate::assign::stdlib_type_path(base), args.as_slice())
                {
                    let mut interfaces: Vec<&str> = Vec::new();
                    for i in tags.iter().filter_map(|t| html_tag_interface(t)) {
                        if !interfaces.contains(&i) {
                            interfaces.push(i);
                        }
                    }
                    let tags = tags.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" | ");
                    let row = (tags, interfaces.join(" | "));
                    if !interfaces.is_empty() && !out.contains(&row) {
                        out.push(row);
                    }
                }
                walk(base, out);
                args.iter().for_each(|a| walk(a, out));
            }
            Ty::Record { fields } => fields.iter().for_each(|f| walk(&f.ty, out)),
            Ty::Fn { params, return_ty, .. } => {
                params.iter().for_each(|p| walk(&p.ty, out));
                walk(return_ty, out);
            }
            Ty::Union { variants } => variants.iter().filter_map(|v| v.payload.as_ref()).for_each(|p| walk(p, out)),
            Ty::Pending(inner) => walk(inner, out),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(ty, &mut out);
    out
}

/// What a type parameter listed by [`explicit_type_params`] is when no type
/// argument is written and no argument bound it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unwritten {
    /// `unknown`: the value is untrusted and nothing says what it is.
    /// `json.parse`'s `T`, which appears in no argument position.
    UnknownTop,
    /// Undecided: an argument carries the parameter, but its type is one the
    /// checker does not hold. `json.parse_with`'s `T` on `User.schema`.
    Undecided,
}

impl Unwritten {
    pub(crate) fn ty(self) -> Ty {
        match self {
            Unwritten::UnknownTop => Ty::UnknownTop,
            Unwritten::Undecided => Ty::Unknown,
        }
    }
}

/// The type parameters of a modeled stdlib function that a written type
/// argument fills, in declaration order, or an empty slice.
///
/// Every other generic row infers its parameters from the arguments
/// (`array.find`'s `T` rides on the array). The call site binds a parameter
/// listed here to the written type argument at the same index, which wins over
/// an argument's binding the way it does in TypeScript; with none written, to
/// what the arguments bound; and failing both, to its [`Unwritten`] type.
/// Leaving it an open `Ty::Param` instead would carry a `T` the reader never
/// wrote into the diagnostic.
pub(crate) fn explicit_type_params(
    module_key: &str,
    field: &str,
) -> &'static [(&'static str, Unwritten)] {
    match (module_key, field) {
        // The value is untrusted and its type is not known, which is
        // TypeScript's own answer for the call with no contextual type.
        ("std/json", "parse") => &[("T", Unwritten::UnknownTop)],
        ("std/json", "parse_with") => &[("T", Unwritten::Undecided)],
        // G423. A state holder's element type is written at the call or
        // carried by the argument; with neither it is undecided rather than
        // `unknown`, so `set.create()` refuses nothing it cannot see.
        ("std/set", "create" | "unique")
        | ("std/store", "create")
        | ("std/collections", "deque") => &[("T", Unwritten::Undecided)],
        // G599. `nullable.none<string>()` names its `T`; with none written
        // it is undecided, so the null fits wherever a `Nullable` is
        // declared, as `null` does under `tsc`.
        ("std/nullable", "none" | "of") => &[("T", Unwritten::Undecided)],
        _ => &[],
    }
}

/// Whether a modeled stdlib function binds its type parameter from a fresh
/// literal argument's widened type (`"a"` binds `string`).
///
/// TypeScript widens such a binding when the parameter appears in the result
/// only inside another type, and keeps the literal when it is the whole
/// result. The G423 constructors are the first kind: `store.create("a")` is a
/// `Store<string>` there, and binding `"a"` would refuse `s.set("b")`, which
/// `tsc` accepts.
pub(crate) fn widens_literal_bindings(module_key: &str, field: &str) -> bool {
    matches!(
        (module_key, field),
        ("std/set", "create" | "unique") | ("std/store", "create") | ("std/collections", "deque")
    )
}

/// Build `Schema<inner>` as a prelude `App`, the type a written `Schema<User>`
/// annotation lowers to, so `json.parse_with`'s `T` binds from it.
fn schema_ty(prelude: &Prelude, inner: Ty) -> Option<Ty> {
    let schema_id = prelude.lookup("Schema")?;
    Some(Ty::App {
        base: Arc::new(Ty::Named {
            symbol: SymbolRef(schema_id.0),
            path: vec![Ident::from("Schema")],
        }),
        args: vec![inner],
    })
}

/// The field set of a stdlib named type, read off the TypeScript the runtime
/// ships. Without it a value of a stdlib type is an opaque blob: `e.kind` on an
/// `fs.FsError` typed `Unknown`, so the `match` over it had an undecidable
/// scrutinee and needed an `else` arm to be safe.
///
/// A field here that `runtime/std/fs.ts` does not declare would be a signature
/// for a member that is not there, so the two are kept in step by hand — the
/// same contract `descriptor_member_ty` keeps with the emitter.
///
/// A generic one (`set.Set<T>`) is read through its application: `ty` may be
/// `set.Set<string>`, and every `T` in the table is that argument. Written bare,
/// with no argument, `T` is undecided, so a member reads as `?` there rather
/// than as a type nobody wrote. [`stdlib_type_params`] lists which types take
/// one.
pub(crate) fn stdlib_type_members(prelude: &Prelude, ty: &Ty) -> Option<Vec<RecordField>> {
    let (base, args) = match ty {
        Ty::App { base, args } => (base.as_ref(), args.as_slice()),
        other => (other, &[][..]),
    };
    let elem = || args.first().cloned().unwrap_or(Ty::Unknown);
    // A member is a method: a function of its parameters, never itself
    // generic, so a type argument written on one is E0233 as `tsc` makes it
    // TS2558.
    let method = |params: Vec<Ty>, ret: Ty| Ty::Fn {
        params: params.into_iter().map(required).collect(),
        return_ty: Arc::new(ret),
        is_async: false,
        type_params: Some(Vec::new()),
    };
    let void = || Ty::Prim(Primitive::Void);
    let whole = || Ty::Prim(Primitive::Int);
    let bool_ = || Ty::Prim(Primitive::Bool);
    let fields: Vec<(&str, Ty)> = match stdlib_type_path(base)? {
        // G423. The three state holders, read off `runtime/std/set.ts`,
        // `store.ts` and `collections.ts`. Before these rows a value of any of
        // them was `Unknown`: `seen.add(5)` on a `Set<string>`, `seen.nope()`
        // and `let s: string = HITS.get()` on a `Store<number>` passed every
        // Glyph stage and only `tsc` refused them. `check_stdlib_signatures.py`
        // holds each table to its runtime type in both directions, so a
        // member added to one side alone fails CI.
        ("set", "Set") => vec![
            ("add", method(vec![elem()], void())),
            ("has", method(vec![elem()], bool_())),
            ("remove", method(vec![elem()], bool_())),
            ("size", method(vec![], whole())),
            ("values", method(vec![], array_ty(prelude, elem())?)),
        ],
        // `update`'s callback is a `fn(T) -> T`, so a lambda written there
        // takes its parameter type from the position (D55).
        ("store", "Store") => vec![
            ("get", method(vec![], elem())),
            ("set", method(vec![elem()], void())),
            (
                "update",
                method(vec![method_callback(elem(), elem())], void()),
            ),
        ],
        ("collections", "Deque") => vec![
            ("push_back", method(vec![elem()], void())),
            ("push_front", method(vec![elem()], void())),
            ("pop_back", method(vec![], option_ty(prelude, elem())?)),
            ("pop_front", method(vec![], option_ty(prelude, elem())?)),
            ("peek_front", method(vec![], option_ty(prelude, elem())?)),
            ("peek_back", method(vec![], option_ty(prelude, elem())?)),
            ("len", method(vec![], whole())),
            ("values", method(vec![], array_ty(prelude, elem())?)),
        ],
        // A seeded generator, read off `runtime/std/random.ts` (G942). Every
        // member advances state no field, index or copy reaches, so each is
        // `Outside` under D5. `int`'s bounds are `int`s, so a fractional bound
        // is refused (D31) where the runtime would draw from the whole numbers
        // between it, and its result is whole. `pick` is generic in its own
        // `T`, bound at the call, so `pick(["a"])` is an `Option<string>`.
        ("random", "Rng") => {
            let t = || Ty::Param {
                name: Ident::from("T"),
                owner: ParamOwner::std_callable("std/random", "Rng.pick"),
            };
            vec![
                ("next", method(vec![], Ty::Prim(Primitive::Number))),
                ("int", method(vec![whole(), whole()], whole())),
                (
                    "bool",
                    Ty::Fn {
                        params: vec![optional(Ty::Prim(Primitive::Number))],
                        return_ty: Arc::new(bool_()),
                        is_async: false,
                        type_params: Some(Vec::new()),
                    },
                ),
                (
                    "pick",
                    Ty::Fn {
                        params: vec![required(array_ty(prelude, t())?)],
                        return_ty: Arc::new(option_ty(prelude, t())?),
                        is_async: false,
                        type_params: Some(vec![Ident::from("T")]),
                    },
                ),
            ]
        }
        ("fs", "FsError") => vec![
            ("kind", stdlib_named("fs", "ErrorKind")),
            ("message", Ty::Prim(Primitive::String)),
        ],
        // Why `path.within` refused a name (G949), shaped as `FsError` is.
        ("path", "PathError") => vec![
            ("kind", stdlib_named("path", "PathErrorKind")),
            ("message", Ty::Prim(Primitive::String)),
        ],
        ("fs", "FileInfo") => vec![
            ("is_dir", Ty::Prim(Primitive::Bool)),
            ("is_file", Ty::Prim(Primitive::Bool)),
            ("size", Ty::Prim(Primitive::Number)),
            ("modified", Ty::Prim(Primitive::Number)),
        ],
        // `index` is a position in the rejected input, so a decode failure can
        // be reported against the source rather than as "somewhere in here".
        // There is no `kind`: every failure in this module is one shape of the
        // same thing, and a one-variant union would be a match with one arm.
        ("url", "Url") => vec![
            ("scheme", Ty::Prim(Primitive::String)),
            ("host", Ty::Prim(Primitive::String)),
            ("port", option_ty(prelude, Ty::Prim(Primitive::Number))?),
            ("path", Ty::Prim(Primitive::String)),
            ("query", Ty::Prim(Primitive::String)),
            ("fragment", option_ty(prelude, Ty::Prim(Primitive::String))?),
        ],
        ("url", "Param") => vec![
            ("key", Ty::Prim(Primitive::String)),
            ("value", Ty::Prim(Primitive::String)),
        ],
        // `kind` is a string-literal union, so a `match` over it is exhaustive
        // under D30 with no catch-all: three named reasons that lead to three
        // different decisions, and `other` keeps the raw errno reachable.
        // The field's type is `ServerErrorKind` by name, so a mismatch on it
        // says `ServerErrorKind` and the literals come from the one table the
        // runtime is checked against (G294).
        ("net", "ServerError") => vec![
            (
                "kind",
                Ty::Imported {
                    module: "std/net".into(),
                    name: Ident::from("ServerErrorKind"),
                },
            ),
            ("message", Ty::Prim(Primitive::String)),
            ("code", Ty::Prim(Primitive::String)),
        ],
        // A live page element, the host's `HTMLElement` in the TypeScript.
        // Opaque on purpose: an empty field set makes every member read E0210,
        // so the only things a program does with one are hand it to a library
        // (`createRoot`) or back to `std/dom`. React owns the DOM it renders,
        // and a write underneath it is a bug.
        ("dom", "Element") => Vec::new(),
        // G387, D52. A database handle's methods, read off
        // `runtime/std/sqlite.ts`. Each `sql` is a `sqlite.Sql`, which is what
        // holds a query's text to a constant (E0239); the parameter array
        // stays unjudged, as it was, and a row stays `unknown` until it is
        // validated into a record.
        ("sqlite", "Db") => {
            let sql = || FnParam {
                name: Some(Ident::from("sql")),
                owned: false,
                ty: stdlib_named("sqlite", "Sql"),
                optional: false,
            };
            let params = || FnParam {
                name: Some(Ident::from("params")),
                owned: false,
                ty: Ty::Unknown,
                optional: false,
            };
            let method = |params: Vec<FnParam>, ret: Ty| Ty::Fn {
                params,
                return_ty: Arc::new(ret),
                is_async: false,
                type_params: None,
            };
            let void = || Ty::Prim(Primitive::Void);
            vec![
                ("exec", method(vec![sql()], void())),
                // The count of changed rows and the last row id are whole
                // (G947).
                ("run", method(vec![sql(), params()], whole())),
                ("last_insert_id", method(Vec::new(), whole())),
                ("query", method(vec![sql(), params()], array_ty(prelude, Ty::Unknown)?)),
                (
                    "query_one",
                    method(vec![sql(), params()], option_ty(prelude, Ty::Unknown)?),
                ),
                ("close", method(Vec::new(), void())),
            ]
        }
        // `kind` is a string-literal union for the reason `ServerError`'s is:
        // a full store and a refused one lead to different decisions, and a
        // `match` over the two is exhaustive with no catch-all.
        ("storage", "StorageError") => vec![
            (
                "kind",
                Ty::StringLiteralUnion(vec!["quota".to_string(), "unavailable".to_string()]),
            ),
            ("message", Ty::Prim(Primitive::String)),
        ],
        ("dns", "MailHost") => vec![
            ("priority", Ty::Prim(Primitive::Number)),
            ("host", Ty::Prim(Primitive::String)),
        ],
        // Why `regex.from_trusted` refused a pattern: the engine's own
        // `SyntaxError` message, which names the pattern and the fault.
        ("regex", "RegexError") => vec![("message", Ty::Prim(Primitive::String))],
        ("bytes", "BytesError") => vec![
            ("message", Ty::Prim(Primitive::String)),
            ("index", Ty::Prim(Primitive::Number)),
        ],
        // A `Decimal` is an object of methods (`runtime/std/decimal.ts`):
        // Glyph has no operator overloading, so `price.add(tax)` is how it
        // computes. Each member is its method's signature, so a call is
        // checked and `d.to_string()` is a `string`.
        ("decimal", "Decimal") => {
            let d = || stdlib_named("decimal", "Decimal");
            let n = || Ty::Prim(Primitive::Number);
            let method = |params: Vec<Ty>, ret: Ty| Ty::Fn {
                params: params
                    .into_iter()
                    .map(|ty| FnParam {
                        name: None,
                        owned: false,
                        ty,
                        optional: false,
                    })
                    .collect(),
                return_ty: Arc::new(ret),
                is_async: false,
                type_params: Some(Vec::new()),
            };
            vec![
                ("add", method(vec![d()], d())),
                ("sub", method(vec![d()], d())),
                ("mul", method(vec![d()], d())),
                ("div", method(vec![d(), n()], d())),
                ("round", method(vec![n()], d())),
                ("neg", method(vec![], d())),
                ("abs", method(vec![], d())),
                // -1, 0 or 1 (G947).
                ("cmp", method(vec![d()], Ty::Prim(Primitive::Int))),
                ("eq", method(vec![d()], Ty::Prim(Primitive::Bool))),
                ("is_zero", method(vec![], Ty::Prim(Primitive::Bool))),
                ("is_negative", method(vec![], Ty::Prim(Primitive::Bool))),
                ("scale", method(vec![], n())),
                ("to_string", method(vec![], Ty::Prim(Primitive::String))),
                ("to_number", method(vec![], n())),
            ]
        }
        // `kind` is a string-literal union rather than a tagged one, so it
        // needs no variant table: D30 exhaustiveness reads the members off
        // `HttpErrorKind`'s entry in `BUILTIN_STRING_LITERAL_UNIONS`. Without this a caller matching `e.kind` gets E0218
        // ("a string match can never be exhaustive") and is told to add a
        // catch-all, which is advice to switch the check off.
        ("fetch", "HttpError") => vec![
            ("status", Ty::Prim(Primitive::Number)),
            ("message", Ty::Prim(Primitive::String)),
            (
                "kind",
                Ty::Imported {
                    module: "std/fetch".into(),
                    name: Ident::from("HttpErrorKind"),
                },
            ),
        ],
        _ => return None,
    };
    Some(
        fields
            .into_iter()
            .map(|(name, ty)| RecordField {
                name: Ident::from(name),
                ty,
                optional: false,
            })
            .collect(),
    )
}


/// The type parameters of a generic stdlib type the checker models, in
/// declaration order, or an empty slice for one that takes none.
///
/// `set.Set<T>` and its two siblings are the generic ones (G423). The member
/// table is read through the application, so `set.Set<string>`'s `add` takes a
/// `string`; `glyph llms --json` publishes the table over these names so the
/// signature gate can quantify it the way the runtime's `export type` does.
pub fn stdlib_type_params(module: &str, name: &str) -> &'static [&'static str] {
    match (module, name) {
        ("set", "Set") | ("store", "Store") | ("collections", "Deque") => &["T"],
        _ => &[],
    }
}

/// The member table of the stdlib type `name` exported by `module_key`
/// (`"std/set"`, `"Set"`), with its type parameters, or `None` for a type
/// whose shape the checker does not model.
///
/// A generic type's table is read over its own parameters (`add` takes `T`),
/// which is how `glyph llms --json` publishes it and how
/// `check_stdlib_signatures.py` compares it with the runtime.
pub fn stdlib_type_member_table(
    prelude: &Prelude,
    module_key: &str,
    name: &str,
) -> Option<(&'static [&'static str], Vec<RecordField>)> {
    let module = module_key.strip_prefix("std/")?;
    let params = stdlib_type_params(module, name);
    let base = stdlib_named(module, name);
    let ty = match params {
        [] => base,
        _ => Ty::App {
            base: Arc::new(base),
            args: params
                .iter()
                .map(|p| Ty::Param {
                    name: Ident::from(*p),
                    owner: ParamOwner::std_type(module_key, name),
                })
                .collect(),
        },
    };
    Some((params, stdlib_type_members(prelude, &ty)?))
}

/// A synchronous callback type `fn(from) -> to`, the parameter a member such
/// as `Store.update` takes.
fn method_callback(from: Ty, to: Ty) -> Ty {
    Ty::Fn {
        params: vec![required(from)],
        return_ty: Arc::new(to),
        is_async: false,
        type_params: None,
    }
}

/// A required parameter of the given type.
fn required(ty: Ty) -> FnParam {
    FnParam { name: None, owned: false, ty, optional: false }
}

/// A parameter the caller may omit. Only the standard library has these; a
/// Glyph `fn` cannot declare one.
fn optional(ty: Ty) -> FnParam {
    FnParam { name: None, owned: false, ty, optional: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::ty_display;

    /// "A function of either kind" is a form for `http.listen`'s handler
    /// (G895, record 389) and the thunks of the five `std/task` joins (record
    /// 390), and nothing else. A new position needs its own ruling; this test
    /// is what keeps the list from growing without one.
    /// A type parameter that takes only a function is a form for
    /// `time.debounce`'s function (record 391), and nothing else. The row
    /// writes a bare type parameter at that position, and the result is the
    /// same parameter.
    #[test]
    fn function_value_params_are_only_the_ruled_positions() {
        assert_eq!(FUNCTION_VALUE_PARAMS, &[("std/time", "debounce", 1)]);
        let prelude = glyph_resolver::build_prelude();
        let Some(Ty::Fn { params, return_ty, .. }) = fn_ty(&prelude, "std/time", "debounce") else {
            panic!("no row for time.debounce");
        };
        assert!(matches!(&params[1].ty, Ty::Param { name, .. } if name.as_ref() == "F"), "{:?}", params[1].ty);
        assert_eq!(params[1].ty, *return_ty);
        assert!(function_value_param("std/time", "debounce", 1));
        assert!(!function_value_param("std/time", "debounce", 0));
        assert!(!function_value_param("std/timers", "after", 1));
    }

    #[test]
    fn either_kind_params_are_only_the_ruled_positions() {
        assert_eq!(
            EITHER_KIND_PARAMS,
            &[
                ("std/http", "listen", 2),
                ("std/task", "all", 0),
                ("std/task", "all_settled", 0),
                ("std/task", "pool", 1),
                ("std/task", "pool_settled", 1),
                ("std/task", "race", 0),
            ]
        );
        let prelude = glyph_resolver::build_prelude();
        let Some(Ty::Fn { params, .. }) = fn_ty(&prelude, "std/http", "listen") else {
            panic!("no row for http.listen");
        };
        assert_eq!(ty_display(&params[2].ty), "fn(http.Request) -> Result<fetch.Response, string>");
        for (field, index) in [("all", 0), ("all_settled", 0), ("pool", 1), ("pool_settled", 1), ("race", 0)] {
            let Some(Ty::Fn { params, is_async, .. }) = fn_ty(&prelude, "std/task", field) else {
                panic!("no row for task.{field}");
            };
            assert!(is_async, "task.{field}");
            assert_eq!(crate::display_ty(&params[index].ty), "Array<fn() -> T>", "task.{field}");
        }
    }

    /// The prelude rows against the file `tsc` checks the same calls with.
    /// Each row is the declaration line it models, written out in TypeScript,
    /// and the signature the checker holds for it, so a change to either side
    /// fails here instead of turning one into a claim the other does not make.
    #[test]
    fn prelude_rows_match_the_prelude_declarations() {
        let path = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime", "glyph-prelude.d.ts"]
            .iter()
            .collect::<std::path::PathBuf>();
        let dts = std::fs::read_to_string(&path).expect("read glyph-prelude.d.ts");
        let prelude = glyph_resolver::build_prelude();
        let rows: [(&str, Option<Ty>, &str); 4] = [
            (
                "declare function print(message: string): void;",
                prelude_fn_ty(PreludeKind::Print),
                "fn(string) -> void",
            ),
            (
                "declare function assert(condition: boolean): void;",
                prelude_fn_ty(PreludeKind::Assert),
                "fn(bool) -> void",
            ),
            (
                "to_string(n: number): string;",
                prelude_member_ty(&prelude, PreludeKind::Number, "to_string"),
                "fn(number) -> string",
            ),
            (
                "parse(s: string): import(\"./std/result\").Result<number, string>;",
                prelude_member_ty(&prelude, PreludeKind::Number, "parse"),
                "fn(string) -> Result<number, string>",
            ),
        ];
        for (declared, modeled, display) in rows {
            assert!(dts.contains(declared), "glyph-prelude.d.ts no longer has `{declared}`");
            let Some(Ty::Fn { params, return_ty, .. }) = modeled else {
                panic!("no function row for `{declared}`");
            };
            let params: Vec<String> = params.iter().map(|p| ty_display(&p.ty)).collect();
            let shown = format!("fn({}) -> {}", params.join(", "), ty_display(&return_ty));
            assert_eq!(shown, display, "for `{declared}`");
        }
    }
}
