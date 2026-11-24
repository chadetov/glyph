//! React's hooks, modeled (G257, D82).
//!
//! Glyph's checker reads no `.d.ts`, so a value imported from `react` has no
//! type here and every hook result was `Ty::Unknown`: `let n: string =
//! count` after `useState(0)` passed `glyph check --no-tsc`, and hover
//! answered nothing on a hook's result. React's own declarations are
//! overloads, unions and `undefined`-bearing defaults that a general reader
//! would lower to `Unknown` anyway, so the hooks a component writes most are
//! modeled here instead, the way `builtin_members.rs` models the built-in
//! members: a small table, held to the real declarations by a CI gate
//! (`scripts/check_react_model.py`).
//!
//! The table is used only when the project's installed `@types/react` has
//! major version 18, the version the gate reads. Any other version, or no
//! types at all, leaves every hook `Ty::Unknown` as before, and hover says
//! why.
//!
//! Three of React's types are modeled, each keyed the way any imported type
//! is (`Ty::Imported { module: "react", name }`), so a written `Dispatch<A>`
//! under `import react { Dispatch }` or `react.Dispatch<A>` under `import
//! react` is the same type a hook hands back:
//! - `Dispatch<A>`, a transparent second name for `fn(A) -> void` (D46);
//! - `SetStateAction<S>`, opaque: it accepts what `S` or `fn(S) -> S` accepts,
//!   and nothing can be read off it;
//! - `MutableRefObject<T>`, a record with the one field `current: T`.
//!
//! A hook's result is a fourth, internal type: the pair `useState` and
//! `useReducer` return, which no source can spell. A destructuring `let`
//! reads it (D48); every other use of it is undecided.

use std::sync::Arc;

use glyph_ast::Ident;

use crate::ty::{FnParam, ModuleKey, ParamOwner, Primitive, RecordField, Ty};

/// The package the table models.
pub const REACT: &str = "react";

/// The `@types/react` major version the table is read against.
pub const MODELED_MAJOR: u32 = 18;

/// The internal name of a hook's result pair. Not an identifier, so no
/// source can name it.
pub(crate) const HOOK_RESULT: &str = "[hook result]";

/// What the project has installed under `node_modules/@types/react`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ReactTypes {
    /// No `@types/react` reachable from the project root, or no project root
    /// at all (a db-less caller, the playground).
    #[default]
    Absent,
    /// The `version` its `package.json` declares.
    Installed { version: String },
}

impl ReactTypes {
    /// The installed version's major number, when one is installed and its
    /// version starts with a number.
    pub fn major(&self) -> Option<u32> {
        match self {
            ReactTypes::Absent => None,
            ReactTypes::Installed { version } => version.split('.').next()?.trim().parse().ok(),
        }
    }

    /// Whether the table applies to this project.
    pub fn modeled(&self) -> bool {
        self.major() == Some(MODELED_MAJOR)
    }
}

/// One modeled hook: the Glyph signature the checker gives it, and the
/// TypeScript overload it models, as `checker.signatureToString` prints that
/// overload from the pinned `@types/react` 18.3.x. The gate asserts the
/// overload exists with exactly that text, and the tests below assert the
/// Glyph signature renders as `glyph`.
pub struct HookRow {
    pub name: &'static str,
    /// The type parameters a written type argument binds, in order. Empty
    /// where the TypeScript parameters are not the modeled ones (`useReducer`
    /// is generic over the reducer `R`), so a written type argument leaves
    /// that call undecided.
    pub generics: &'static [&'static str],
    /// The (required, total) parameter count, the same in the Glyph
    /// signature and in the overload.
    pub arity: (usize, usize),
    pub glyph: &'static str,
    pub ts: &'static str,
}

/// The modeled hooks.
pub const HOOK_ROWS: &[HookRow] = &[
    HookRow {
        name: "useState",
        generics: &["S"],
        arity: (1, 1),
        glyph: "fn(S) -> [S, Dispatch<SetStateAction<S>>]",
        ts: "<S>(initialState: S | (() => S)) => [S, Dispatch<SetStateAction<S>>]",
    },
    HookRow {
        name: "useReducer",
        generics: &[],
        arity: (2, 2),
        glyph: "fn(fn(S, A) -> S, S) -> [S, Dispatch<A>]",
        ts: "<R extends Reducer<any, any>>(reducer: R, initialState: ReducerState<R>, initializer?: undefined) => [ReducerState<R>, Dispatch<ReducerAction<R>>]",
    },
    HookRow {
        name: "useMemo",
        generics: &["T"],
        arity: (2, 2),
        glyph: "fn(fn() -> T, Array<unknown>) -> T",
        ts: "<T>(factory: () => T, deps: DependencyList) => T",
    },
    HookRow {
        name: "useCallback",
        generics: &["F"],
        arity: (2, 2),
        glyph: "fn(F, Array<unknown>) -> F",
        ts: "<T extends Function>(callback: T, deps: DependencyList) => T",
    },
    HookRow {
        name: "useRef",
        generics: &["T"],
        arity: (1, 1),
        glyph: "fn(T) -> MutableRefObject<T>",
        ts: "<T>(initialValue: T) => MutableRefObject<T>",
    },
    HookRow {
        name: "useEffect",
        generics: &[],
        arity: (1, 2),
        glyph: "fn(fn() -> void, Array<unknown>) -> void",
        ts: "(effect: EffectCallback, deps?: DependencyList | undefined) => void",
    },
    HookRow {
        name: "useLayoutEffect",
        generics: &[],
        arity: (1, 2),
        glyph: "fn(fn() -> void, Array<unknown>) -> void",
        ts: "(effect: EffectCallback, deps?: DependencyList | undefined) => void",
    },
];

/// The hooks whose first argument is an effect, which React calls after a
/// render and whose return it calls as the effect's cleanup (G594, D83).
/// `useInsertionEffect` is not a modeled row, but it takes the same
/// `EffectCallback`, so what its effect returns is judged the same way.
pub const EFFECT_HOOKS: &[&str] = &["useEffect", "useLayoutEffect", "useInsertionEffect"];

/// One of React's types the rows above lean on, with its declaration as the
/// pinned `@types/react` writes it (whitespace collapsed). `importable` types
/// are the three a program can name; the rest are the shapes the hook
/// parameters were read from (`fn() -> void` for `EffectCallback`, whose
/// cleanup return R2 owns, and `Array<unknown>` for `DependencyList`).
pub struct TypeRow {
    pub name: &'static str,
    pub importable: bool,
    pub ts: &'static str,
}

pub const TYPE_ROWS: &[TypeRow] = &[
    TypeRow {
        name: "Dispatch",
        importable: true,
        ts: "type Dispatch<A> = (value: A) => void;",
    },
    TypeRow {
        name: "SetStateAction",
        importable: true,
        ts: "type SetStateAction<S> = S | ((prevState: S) => S);",
    },
    TypeRow {
        name: "MutableRefObject",
        importable: true,
        ts: "interface MutableRefObject<T> { current: T; }",
    },
    TypeRow {
        name: "EffectCallback",
        importable: false,
        ts: "type EffectCallback = () => void | Destructor;",
    },
    TypeRow {
        name: "DependencyList",
        importable: false,
        ts: "type DependencyList = readonly unknown[];",
    },
];

/// The hooks React 18 exports that the table does not model. Hover names them
/// as typed by `tsc` only.
pub const UNMODELED_HOOKS: &[&str] = &[
    "useContext",
    "useDebugValue",
    "useDeferredValue",
    "useId",
    "useImperativeHandle",
    "useInsertionEffect",
    "useSyncExternalStore",
    "useTransition",
];

fn imported(name: &str) -> Ty {
    Ty::Imported {
        module: ModuleKey::from(REACT),
        name: Ident::from(name),
    }
}

fn app(name: &str, args: Vec<Ty>) -> Ty {
    Ty::App {
        base: Arc::new(imported(name)),
        args,
    }
}

/// `Dispatch<A>`.
pub fn dispatch(a: Ty) -> Ty {
    app("Dispatch", vec![a])
}

/// `SetStateAction<S>`.
pub fn set_state_action(s: Ty) -> Ty {
    app("SetStateAction", vec![s])
}

/// `MutableRefObject<T>`.
pub fn mutable_ref(t: Ty) -> Ty {
    app("MutableRefObject", vec![t])
}

/// A hook's result pair.
pub fn hook_result(items: Vec<Ty>) -> Ty {
    app(HOOK_RESULT, items)
}

/// The arguments of `ty` when it is an application of the modeled `name`.
fn modeled_args<'t>(ty: &'t Ty, name: &str) -> Option<&'t [Ty]> {
    let Ty::App { base, args } = ty else { return None };
    match base.as_ref() {
        Ty::Imported { module, name: n } if module.as_str() == REACT && n.as_ref() == name => {
            Some(args.as_slice())
        }
        _ => None,
    }
}

/// The elements of a hook's result pair.
pub fn hook_result_items(ty: &Ty) -> Option<&[Ty]> {
    modeled_args(ty, HOOK_RESULT)
}

/// The `S` of a `SetStateAction<S>`.
pub fn set_state_action_arg(ty: &Ty) -> Option<&Ty> {
    match modeled_args(ty, "SetStateAction")? {
        [s] => Some(s),
        _ => None,
    }
}

/// `fn(S) -> S`, the updater a `SetStateAction<S>` also accepts.
pub fn updater(s: &Ty) -> Ty {
    Ty::Fn {
        params: vec![param("prev", s.clone())],
        return_ty: Arc::new(s.clone()),
        is_async: false,
        type_params: Some(Vec::new()),
    }
}

/// What `Dispatch<A>` and `MutableRefObject<T>` stand for: `fn(A) -> void`
/// and `{ current: T }`. `None` for every other type, including a bare
/// `Dispatch` with no argument, which says nothing about its parameter.
pub fn transparent_body(ty: &Ty) -> Option<Ty> {
    if let Some([a]) = modeled_args(ty, "Dispatch") {
        return Some(Ty::Fn {
            params: vec![param("value", a.clone())],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: Some(Vec::new()),
        });
    }
    if let Some([t]) = modeled_args(ty, "MutableRefObject") {
        return Some(Ty::Record {
            fields: vec![RecordField {
                name: Ident::from("current"),
                ty: t.clone(),
                optional: false,
            }],
        });
    }
    None
}

fn param(name: &str, ty: Ty) -> FnParam {
    FnParam {
        name: Some(Ident::from(name)),
        owned: false,
        ty,
        optional: false,
    }
}

fn optional(name: &str, ty: Ty) -> FnParam {
    FnParam {
        optional: true,
        ..param(name, ty)
    }
}

/// A type parameter of the hook `hook`.
fn tp(hook: &str, name: &str) -> Ty {
    Ty::Param {
        name: Ident::from(name),
        owner: ParamOwner::std_callable(REACT, hook),
    }
}

fn void_fn() -> Ty {
    Ty::Fn {
        params: Vec::new(),
        return_ty: Arc::new(Ty::Prim(Primitive::Void)),
        is_async: false,
        type_params: Some(Vec::new()),
    }
}

/// The row for `name`, when the table models it.
pub fn hook_row(name: &str) -> Option<&'static HookRow> {
    HOOK_ROWS.iter().find(|r| r.name == name)
}

/// The modeled signature of the hook `name`, generic as declared. `deps` is
/// `Array<unknown>`, built by the caller from the prelude's `Array`.
pub fn hook_ty(name: &str, deps: Ty) -> Option<Ty> {
    let row = hook_row(name)?;
    let p = |n: &str| tp(name, n);
    let (params, ret) = match name {
        "useState" => (
            vec![param("initial", p("S"))],
            hook_result(vec![p("S"), dispatch(set_state_action(p("S")))]),
        ),
        "useReducer" => {
            let reducer = Ty::Fn {
                params: vec![param("state", p("S")), param("action", p("A"))],
                return_ty: Arc::new(p("S")),
                is_async: false,
                type_params: Some(Vec::new()),
            };
            (
                vec![param("reducer", reducer), param("initial", p("S"))],
                hook_result(vec![p("S"), dispatch(p("A"))]),
            )
        }
        "useMemo" => (
            vec![
                param(
                    "factory",
                    Ty::Fn {
                        params: Vec::new(),
                        return_ty: Arc::new(p("T")),
                        is_async: false,
                        type_params: Some(Vec::new()),
                    },
                ),
                param("deps", deps),
            ],
            p("T"),
        ),
        "useCallback" => (vec![param("callback", p("F")), param("deps", deps)], p("F")),
        "useRef" => (vec![param("initial", p("T"))], mutable_ref(p("T"))),
        "useEffect" | "useLayoutEffect" => (
            vec![param("effect", void_fn()), optional("deps", deps)],
            Ty::Prim(Primitive::Void),
        ),
        _ => return None,
    };
    Some(Ty::Fn {
        params,
        return_ty: Arc::new(ret),
        is_async: false,
        // The parameters a call binds. `useReducer`'s are its own, `S` and
        // `A`, read off the reducer; a written type argument never reaches
        // them, since `specialize` leaves that call undecided.
        type_params: Some(match name {
            "useReducer" => vec![Ident::from("S"), Ident::from("A")],
            _ => row.generics.iter().map(|g| Ident::from(*g)).collect(),
        }),
    })
}

/// The signature one call of the hook `name` is checked against, given the
/// types of its arguments and how many type arguments it writes, or
/// `Ty::Unknown` where the call is one of the forms the table leaves to `tsc`:
/// - `useState()` and `useRef()` with no argument, whose type is `undefined`;
/// - `useReducer` with a written type argument (TypeScript's parameter is the
///   reducer type, not the state), with a third argument, or with a reducer
///   that is not a function of two parameters (React's
///   `ReducerWithoutAction` overloads).
///
/// A `useState` argument that is a function of no parameters is the lazy
/// form: `S` is what it returns.
pub fn specialize(name: &str, sig: Ty, args: &[Ty], type_args: usize) -> Ty {
    match name {
        "useState" | "useRef" if args.is_empty() => Ty::Unknown,
        "useState" => {
            let lazy = matches!(
                args.first(),
                Some(Ty::Fn { params, is_async: false, .. }) if params.is_empty()
            );
            match (lazy, sig) {
                (true, Ty::Fn { mut params, return_ty, is_async, type_params }) => {
                    params[0].ty = Ty::Fn {
                        params: Vec::new(),
                        return_ty: Arc::new(tp(name, "S")),
                        is_async: false,
                        type_params: Some(Vec::new()),
                    };
                    Ty::Fn { params, return_ty, is_async, type_params }
                }
                (_, sig) => sig,
            }
        }
        "useReducer" => {
            let two_params = matches!(args.first(), Some(Ty::Fn { params, .. }) if params.len() == 2);
            if type_args > 0 || args.len() != 2 || !two_params {
                return Ty::Unknown;
            }
            sig
        }
        _ => sig,
    }
}

/// What hover says on a name `react` exports that Glyph does not type: a
/// hook the table leaves out, or any hook when the table does not apply to
/// the project. `None` for a name the table types, which hovers as its
/// type, and for a name that is not a hook at all.
pub fn untyped_note(react: &ReactTypes, name: &str) -> Option<String> {
    let modeled = hook_row(name).is_some();
    if !modeled && !UNMODELED_HOOKS.contains(&name) {
        return None;
    }
    let installed = match react {
        ReactTypes::Absent => "this project has no `@types/react` installed".to_string(),
        ReactTypes::Installed { version } => {
            let major = react.major().map(|m| m.to_string()).unwrap_or_else(|| version.clone());
            format!("this project has {major}")
        }
    };
    if modeled && !react.modeled() {
        return Some(format!(
            "`{name}` is typed by `tsc` only: Glyph models `@types/react` {MODELED_MAJOR} and {installed}"
        ));
    }
    if modeled {
        return None;
    }
    let names: Vec<String> = HOOK_ROWS.iter().map(|r| format!("`{}`", r.name)).collect();
    Some(format!(
        "`{name}` is typed by `tsc` only: Glyph models {} from `@types/react` {MODELED_MAJOR}",
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_ty;

    fn deps() -> Ty {
        Ty::App {
            base: Arc::new(Ty::Named {
                symbol: crate::ty::SymbolRef(0),
                path: vec![Ident::from("Array")],
            }),
            args: vec![Ty::UnknownTop],
        }
    }

    /// Each row's Glyph signature renders as the row says, so the text the
    /// gate holds beside the TypeScript overload is the checker's own type.
    #[test]
    fn every_row_renders_as_its_glyph_text() {
        for row in HOOK_ROWS {
            let ty = hook_ty(row.name, deps()).expect("a row has a signature");
            assert_eq!(display_ty(&ty), row.glyph, "{}", row.name);
        }
    }

    /// The row's arity is its signature's: required parameters, then all.
    #[test]
    fn a_rows_arity_is_its_signatures() {
        for row in HOOK_ROWS {
            let Some(Ty::Fn { params, .. }) = hook_ty(row.name, deps()) else {
                panic!("{} has no signature", row.name)
            };
            let required = params.iter().filter(|p| !p.optional).count();
            assert_eq!((required, params.len()), row.arity, "{}", row.name);
        }
    }

    /// The written type parameters of a row are the ones its signature
    /// declares, and each is one a parameter or the result uses.
    #[test]
    fn a_rows_generics_are_its_signatures() {
        for row in HOOK_ROWS {
            let Some(Ty::Fn { type_params, .. }) = hook_ty(row.name, deps()) else {
                panic!("{} has no signature", row.name)
            };
            let declared: Vec<String> = type_params.unwrap().iter().map(|g| g.to_string()).collect();
            if row.name != "useReducer" {
                assert_eq!(declared, row.generics, "{}", row.name);
            }
            for g in row.generics {
                assert!(row.glyph.contains(g), "{} declares `{g}` and never uses it", row.name);
            }
        }
    }

    #[test]
    fn the_modeled_types_render_by_their_react_names() {
        let n = Ty::Prim(Primitive::Number);
        assert_eq!(
            display_ty(&hook_result(vec![n.clone(), dispatch(set_state_action(n.clone()))])),
            "[number, Dispatch<SetStateAction<number>>]"
        );
        assert_eq!(display_ty(&mutable_ref(n)), "MutableRefObject<number>");
    }

    #[test]
    fn only_major_18_is_modeled() {
        let v = |s: &str| ReactTypes::Installed { version: s.to_string() };
        assert!(v("18.3.31").modeled());
        assert!(!v("19.0.1").modeled());
        assert!(!ReactTypes::Absent.modeled());
        assert_eq!(
            untyped_note(&v("19.0.1"), "useState").unwrap(),
            "`useState` is typed by `tsc` only: Glyph models `@types/react` 18 and this project has 19"
        );
        assert!(untyped_note(&v("18.3.31"), "useState").is_none());
        assert!(untyped_note(&v("18.3.31"), "useContext").unwrap().starts_with("`useContext` is typed by `tsc` only"));
        assert!(untyped_note(&v("18.3.31"), "createElement").is_none());
    }

    #[test]
    fn the_forms_the_table_leaves_to_tsc_are_undecided() {
        let sig = || hook_ty("useState", deps()).unwrap();
        assert_eq!(specialize("useState", sig(), &[], 0), Ty::Unknown);
        let red = || hook_ty("useReducer", deps()).unwrap();
        let one = Ty::Fn {
            params: vec![param("s", Ty::Prim(Primitive::Number))],
            return_ty: Arc::new(Ty::Prim(Primitive::Number)),
            is_async: false,
            type_params: Some(Vec::new()),
        };
        let n = Ty::Prim(Primitive::Number);
        assert_eq!(specialize("useReducer", red(), &[one, n.clone()], 0), Ty::Unknown);
        let lazy = Ty::Fn {
            params: Vec::new(),
            return_ty: Arc::new(n.clone()),
            is_async: false,
            type_params: Some(Vec::new()),
        };
        let Ty::Fn { params, .. } = specialize("useState", sig(), &[lazy], 0) else { panic!() };
        assert_eq!(display_ty(&params[0].ty), "fn() -> S");
    }
}
