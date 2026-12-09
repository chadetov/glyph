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
//! one of the major versions the gate reads, 18 or 19 (G637). Each row says
//! which majors it holds for: most hooks are declared the same way in both,
//! and where a declaration changed (`useReducer`'s parameters, `useRef`'s
//! result) the row is written once per major. Any other version, or no types
//! at all, leaves every hook `Ty::Unknown` as before, and hover says why.
//!
//! The modeled types are keyed the way any imported type is (`Ty::Imported
//! { module: "react", name }`), so a written `Dispatch<A>` under `import
//! react { Dispatch }` or `react.Dispatch<A>` under `import react` is the
//! same type a hook hands back:
//! - `Dispatch<A>`, a transparent second name for `fn(A) -> void` (D46);
//! - `SetStateAction<S>`, opaque: it accepts what `S` or `fn(S) -> S` accepts,
//!   and nothing can be read off it;
//! - `MutableRefObject<T>`, a record with the one field `current: T`;
//! - under 19 only, `RefObject<T>`, the same record, which is what 19's
//!   `useRef` returns. 18's `RefObject` has a `readonly current: T | null`
//!   and is not modeled.
//! - `Context<T>`, opaque, which `createContext` hands back and `useContext`
//!   reads `T` from (G635, G636). Its `Provider` member, and under 19 the
//!   context itself, render as an element whose props are `ProviderProps<T>`
//!   (D100); nothing else is read off it;
//! - `TransitionStartFunction`, a second name for a function of one
//!   argument returning nothing, the argument left undecided (G636).
//!
//! The table also holds the one function `react` exports that is not a
//! hook and that Glyph types, `createContext` (`FN_ROWS`, D100). It is kept
//! apart from the hooks because D84 counts every hook row as a hook, and a
//! context is made once at module level, not once per render.
//!
//! A hook's result is one more, internal type: the pair `useState`,
//! `useReducer` and `useTransition` return, which no source can spell. A
//! destructuring `let` reads it (D48), and so does an index at a literal
//! position (G591, `assign/hook_pair.rs`); it is an array receiver to the
//! method rules (G592). Any other use of it is undecided (G593).

use std::sync::Arc;

use glyph_ast::Ident;

use crate::ty::{FnParam, ModuleKey, ParamOwner, Primitive, RecordField, Ty};

/// The package the table models.
pub const REACT: &str = "react";

/// The `@types/react` major versions the table is read against, each
/// pinned in `.github/ci-tools` and read by the gate.
pub const MODELED_MAJORS: &[u32] = &[18, 19];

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

    /// The installed major, when the table models it.
    pub fn modeled_major(&self) -> Option<u32> {
        self.major().filter(|m| MODELED_MAJORS.contains(m))
    }

    /// Whether the table applies to this project.
    pub fn modeled(&self) -> bool {
        self.modeled_major().is_some()
    }
}

/// The modeled majors as prose: "18 and 19".
fn majors_text() -> String {
    let all: Vec<String> = MODELED_MAJORS.iter().map(|m| m.to_string()).collect();
    match all.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// One modeled hook under the majors it lists: the Glyph signature the
/// checker gives it, and the TypeScript overload it models, as
/// `checker.signatureToString` prints that overload from each pinned
/// `@types/react` it lists. The gate asserts the overload exists with
/// exactly that text in each, and the tests below assert the Glyph signature
/// renders as `glyph`. A hook has at most one row per major.
pub struct HookRow {
    pub name: &'static str,
    /// The `@types/react` majors this row holds for.
    pub majors: &'static [u32],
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
        majors: &[18, 19],
        generics: &["S"],
        arity: (1, 1),
        glyph: "fn(S) -> [S, Dispatch<SetStateAction<S>>]",
        ts: "<S>(initialState: S | (() => S)) => [S, Dispatch<SetStateAction<S>>]",
    },
    HookRow {
        name: "useReducer",
        majors: &[18],
        generics: &[],
        arity: (2, 2),
        glyph: "fn(fn(S, A) -> S, S) -> [S, Dispatch<A>]",
        ts: "<R extends Reducer<any, any>>(reducer: R, initialState: ReducerState<R>, initializer?: undefined) => [ReducerState<R>, Dispatch<ReducerAction<R>>]",
    },
    // 19 declares the action as a tuple of the reducer's remaining
    // parameters (`A extends [] | [any]`) and names the dispatcher
    // `ActionDispatch<A>`, `(...args: A) => void`. For a reducer of two
    // parameters that is `(action: A) => void`, the function `Dispatch<A>`
    // names, so the row hands back `Dispatch<A>` as 18's does. A written type
    // argument binds the tuple, not the action, so it is left to `tsc`.
    HookRow {
        name: "useReducer",
        majors: &[19],
        generics: &[],
        arity: (2, 2),
        glyph: "fn(fn(S, A) -> S, S) -> [S, Dispatch<A>]",
        ts: "<S, A extends AnyActionArg>(reducer: (prevState: S, ...args: A) => S, initialState: S) => [S, ActionDispatch<A>]",
    },
    HookRow {
        name: "useMemo",
        majors: &[18, 19],
        generics: &["T"],
        arity: (2, 2),
        glyph: "fn(fn() -> T, Array<unknown>) -> T",
        ts: "<T>(factory: () => T, deps: DependencyList) => T",
    },
    HookRow {
        name: "useCallback",
        majors: &[18, 19],
        generics: &["F"],
        arity: (2, 2),
        glyph: "fn(F, Array<unknown>) -> F",
        ts: "<T extends Function>(callback: T, deps: DependencyList) => T",
    },
    HookRow {
        name: "useRef",
        majors: &[18],
        generics: &["T"],
        arity: (1, 1),
        glyph: "fn(T) -> MutableRefObject<T>",
        ts: "<T>(initialValue: T) => MutableRefObject<T>",
    },
    HookRow {
        name: "useRef",
        majors: &[19],
        generics: &["T"],
        arity: (1, 1),
        glyph: "fn(T) -> RefObject<T>",
        ts: "<T>(initialValue: T) => RefObject<T>",
    },
    // G636: the hooks outside G257's first seven. `useContext` reads the
    // `T` of the `Context<T>` that `createContext` hands back (G635).
    HookRow {
        name: "useContext",
        majors: &[18, 19],
        generics: &["T"],
        arity: (1, 1),
        glyph: "fn(Context<T>) -> T",
        ts: "<T>(context: Context<T>) => T",
    },
    HookRow {
        name: "useId",
        majors: &[18, 19],
        generics: &[],
        arity: (0, 0),
        glyph: "fn() -> string",
        ts: "() => string",
    },
    HookRow {
        name: "useTransition",
        majors: &[18, 19],
        generics: &[],
        arity: (0, 0),
        glyph: "fn() -> [bool, TransitionStartFunction]",
        ts: "() => [boolean, TransitionStartFunction]",
    },
    HookRow {
        name: "useDeferredValue",
        majors: &[18],
        generics: &["T"],
        arity: (1, 1),
        glyph: "fn(T) -> T",
        ts: "<T>(value: T) => T",
    },
    // 19 adds the value rendered first, `initialValue`.
    HookRow {
        name: "useDeferredValue",
        majors: &[19],
        generics: &["T"],
        arity: (1, 2),
        glyph: "fn(T, T) -> T",
        ts: "<T>(value: T, initialValue?: T | undefined) => T",
    },
    HookRow {
        name: "useSyncExternalStore",
        majors: &[18, 19],
        generics: &["Snapshot"],
        arity: (2, 3),
        glyph: "fn(fn(fn() -> void) -> fn() -> void, fn() -> Snapshot, fn() -> Snapshot) -> Snapshot",
        ts: "<Snapshot>(subscribe: (onStoreChange: () => void) => () => void, getSnapshot: () => Snapshot, getServerSnapshot?: (() => Snapshot) | undefined) => Snapshot",
    },
    // `Ref<T>` is a union of a callback, a ref object and `null`, which
    // Glyph cannot hold, and `R extends T` ties the handle to it, so the ref
    // and the handle are `unknown`: what is judged is the arity, that `init`
    // is a function of no parameters, and the `void` result. A written type
    // argument binds `T` and `R`, which the row does not hold, so that call
    // is left to `tsc` (`specialize`).
    HookRow {
        name: "useImperativeHandle",
        majors: &[18, 19],
        generics: &[],
        arity: (2, 3),
        glyph: "fn(unknown, fn() -> unknown, Array<unknown>) -> void",
        ts: "<T, R extends T>(ref: Ref<T> | undefined, init: () => R, deps?: DependencyList | undefined) => void",
    },
    HookRow {
        name: "useEffect",
        majors: &[18, 19],
        generics: &[],
        arity: (1, 2),
        glyph: "fn(fn() -> void, Array<unknown>) -> void",
        ts: "(effect: EffectCallback, deps?: DependencyList | undefined) => void",
    },
    HookRow {
        name: "useLayoutEffect",
        majors: &[18, 19],
        generics: &[],
        arity: (1, 2),
        glyph: "fn(fn() -> void, Array<unknown>) -> void",
        ts: "(effect: EffectCallback, deps?: DependencyList | undefined) => void",
    },
];

/// The functions `react` exports that the table types and that are not
/// hooks (D100). Held to the pinned declarations by the same gate as
/// `HOOK_ROWS`, and never counted as a hook by D84.
///
/// `createContext`'s `T` sits inside its result, so a fresh literal default
/// binds its widened type, as `tsc` infers it: `createContext("light")` is a
/// `Context<string>` (the call widens it itself, as a hook's state is
/// widened, whatever the general binder does with a literal argument). Its
/// parameter is required under both majors, so `createContext<T>()` is
/// refused for its missing argument, as `tsc` refuses it (TS2554).
pub const FN_ROWS: &[HookRow] = &[HookRow {
    name: "createContext",
    majors: &[18, 19],
    generics: &["T"],
    arity: (1, 1),
    glyph: "fn(T) -> Context<T>",
    ts: "<T>(defaultValue: T) => Context<T>",
}];

/// The hooks whose first argument is an effect, which React calls after a
/// render and whose return it calls as the effect's cleanup (G594, D83).
/// `useInsertionEffect` is not a modeled row, but it takes the same
/// `EffectCallback`, so what its effect returns is judged the same way.
pub const EFFECT_HOOKS: &[&str] = &["useEffect", "useLayoutEffect", "useInsertionEffect"];

/// One of React's types the rows above lean on, with its declaration as each
/// pinned `@types/react` it lists writes it (comments dropped, whitespace
/// collapsed). `importable` types are the ones a program can name; the rest
/// are the shapes the hook parameters were read from (`fn() -> void` for
/// `EffectCallback`, whose cleanup return R2 owns, and `Array<unknown>` for
/// `DependencyList`).
pub struct TypeRow {
    pub name: &'static str,
    /// The `@types/react` majors this row holds for.
    pub majors: &'static [u32],
    pub importable: bool,
    pub ts: &'static str,
}

pub const TYPE_ROWS: &[TypeRow] = &[
    TypeRow {
        name: "Dispatch",
        majors: &[18, 19],
        importable: true,
        ts: "type Dispatch<A> = (value: A) => void;",
    },
    TypeRow {
        name: "SetStateAction",
        majors: &[18, 19],
        importable: true,
        ts: "type SetStateAction<S> = S | ((prevState: S) => S);",
    },
    TypeRow {
        name: "MutableRefObject",
        majors: &[18, 19],
        importable: true,
        ts: "interface MutableRefObject<T> { current: T; }",
    },
    // 18's, which its `useRef<T>(initialValue: T | null)` overload returns
    // (G741): `current` reads as `Nullable<T>` and cannot be written.
    TypeRow {
        name: "RefObject",
        majors: &[18],
        importable: true,
        ts: "interface RefObject<T> { readonly current: T | null; }",
    },
    TypeRow {
        name: "RefObject",
        majors: &[19],
        importable: true,
        ts: "interface RefObject<T> { current: T; }",
    },
    // Opaque, made by `createContext` (G635). Its `Provider` member, and
    // under 19 the context itself, render with `ProviderProps<T>` (D100);
    // `Consumer` and `displayName` are not modeled.
    TypeRow {
        name: "Context",
        majors: &[18],
        importable: true,
        ts: "interface Context<T> { Provider: Provider<T>; Consumer: Consumer<T>; displayName?: string | undefined; }",
    },
    TypeRow {
        name: "Context",
        majors: &[19],
        importable: true,
        ts: "interface Context<T> extends Provider<T> { Provider: Provider<T>; Consumer: Consumer<T>; displayName?: string | undefined; }",
    },
    // What a context's provider element takes (D100): `value` is judged
    // against the context's `T` as any attribute is against its field, and
    // `children` is not judged. Not importable: no source writes it.
    TypeRow {
        name: "ProviderProps",
        majors: &[18, 19],
        importable: false,
        ts: "interface ProviderProps<T> { value: T; children?: ReactNode | undefined; }",
    },
    // A function of one argument returning nothing. Its argument is
    // `TransitionFunction`, whose return is `VoidOrUndefinedOnly` under 18
    // and may also be a `Promise` of it under 19, so the argument is left
    // undecided under both.
    TypeRow {
        name: "TransitionStartFunction",
        majors: &[18, 19],
        importable: true,
        ts: "interface TransitionStartFunction { (callback: TransitionFunction): void; }",
    },
    TypeRow {
        name: "EffectCallback",
        majors: &[18, 19],
        importable: false,
        ts: "type EffectCallback = () => void | Destructor;",
    },
    TypeRow {
        name: "DependencyList",
        majors: &[18, 19],
        importable: false,
        ts: "type DependencyList = readonly unknown[];",
    },
];

/// The hooks React exports that the table does not model, each with the
/// majors that export it. Hover names them as typed by `tsc` only, and D84
/// counts them as hooks whichever major is installed (G689). React's `use`
/// is not one: React documents that it may be called inside a condition or
/// a loop, so it is neither listed here nor counted (record 243).
/// `useFormStatus` comes from `react-dom`, not `react`.
pub const UNMODELED_HOOKS: &[(&str, &[u32])] = &[
    ("useDebugValue", &[18, 19]),
    ("useInsertionEffect", &[18, 19]),
    ("useActionState", &[19]),
    ("useOptimistic", &[19]),
    ("useEffectEvent", &[19]),
];

/// Whether `name` is a hook React exports, under some modeled major, that
/// the table does not model.
pub fn is_unmodeled_hook(name: &str) -> bool {
    UNMODELED_HOOKS.iter().any(|(n, _)| *n == name)
}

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

/// The name of the ref object `useRef` returns under `major`:
/// `MutableRefObject` under 18 and `RefObject` under 19.
pub fn ref_object_name(major: u32) -> &'static str {
    match major {
        18 => "MutableRefObject",
        _ => "RefObject",
    }
}

/// The `T` of 18's `RefObject<T>`, whose `current` is a `readonly` field
/// holding `T | null` (G741). `None` under any other major, and for any
/// other type.
pub fn readonly_ref_arg(ty: &Ty, major: u32) -> Option<&Ty> {
    match (major, modeled_args(ty, "RefObject")?) {
        (18, [t]) => Some(t),
        _ => None,
    }
}

/// The ref object `useRef` returns under `major`, holding `T`.
pub fn ref_object(major: u32, t: Ty) -> Ty {
    app(ref_object_name(major), vec![t])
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

/// What `Dispatch<A>` and `MutableRefObject<T>` stand for under `major`:
/// `fn(A) -> void` and `{ current: T }`, and under 19 `RefObject<T>` as
/// well, which 19 declares as the same record. `None` for every other type,
/// including a bare `Dispatch` with no argument, which says nothing about
/// its parameter, and 18's `RefObject`, which is not modeled.
pub fn transparent_body(ty: &Ty, major: u32) -> Option<Ty> {
    if let Some([a]) = modeled_args(ty, "Dispatch") {
        return Some(Ty::Fn {
            params: vec![param("value", a.clone())],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: Some(Vec::new()),
        });
    }
    if matches!(ty, Ty::Imported { module, name } if module.as_str() == REACT && name.as_ref() == "TransitionStartFunction")
    {
        return Some(Ty::Fn {
            params: vec![param("callback", Ty::Unknown)],
            return_ty: Arc::new(Ty::Prim(Primitive::Void)),
            is_async: false,
            type_params: Some(Vec::new()),
        });
    }
    // D100: the provider's `value` is the context's `T`. `children` is
    // React's `ReactNode`, which Glyph does not hold, so it is not judged.
    if let Some([t]) = modeled_args(ty, "ProviderProps") {
        return Some(Ty::Record {
            fields: vec![
                RecordField {
                    name: Ident::from("value"),
                    ty: t.clone(),
                    optional: false,
                },
                RecordField {
                    name: Ident::from("children"),
                    ty: Ty::Unknown,
                    optional: true,
                },
            ],
        });
    }
    let ref_object = match major {
        18 => None,
        _ => modeled_args(ty, "RefObject"),
    };
    if let Some([t]) = modeled_args(ty, "MutableRefObject").or(ref_object) {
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

/// The row for `name` under `major`, when the table models it there.
pub fn hook_row(name: &str, major: u32) -> Option<&'static HookRow> {
    HOOK_ROWS.iter().find(|r| r.name == name && r.majors.contains(&major))
}

/// Whether some major's table models `name`.
pub fn is_table_hook(name: &str) -> bool {
    HOOK_ROWS.iter().any(|r| r.name == name)
}

/// The row that types `name` under `major`, a hook's or a function's
/// (`FN_ROWS`), when the table models it there.
pub fn typed_row(name: &str, major: u32) -> Option<&'static HookRow> {
    hook_row(name, major).or_else(|| FN_ROWS.iter().find(|r| r.name == name && r.majors.contains(&major)))
}

/// `Context<T>`.
pub fn context(t: Ty) -> Ty {
    app("Context", vec![t])
}

/// The `T` of a `Context<T>`.
pub fn context_arg(ty: &Ty) -> Option<&Ty> {
    match modeled_args(ty, "Context")? {
        [t] => Some(t),
        _ => None,
    }
}

/// `ProviderProps<T>`, the props a context's provider element takes (D100).
pub fn provider_props(t: Ty) -> Ty {
    app("ProviderProps", vec![t])
}

/// The modeled signature of the hook `name` under `major`, generic as
/// declared. `deps` is `Array<unknown>`, built by the caller from the
/// prelude's `Array`.
pub fn hook_ty(name: &str, deps: Ty, major: u32) -> Option<Ty> {
    let row = typed_row(name, major)?;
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
        "useRef" => (vec![param("initial", p("T"))], ref_object(major, p("T"))),
        "useContext" => (vec![param("context", context(p("T")))], p("T")),
        "createContext" => (vec![param("default", p("T"))], context(p("T"))),
        "useId" => (Vec::new(), Ty::Prim(Primitive::String)),
        "useTransition" => (
            Vec::new(),
            hook_result(vec![Ty::Prim(Primitive::Bool), imported("TransitionStartFunction")]),
        ),
        "useDeferredValue" => match major {
            18 => (vec![param("value", p("T"))], p("T")),
            _ => (vec![param("value", p("T")), optional("initial", p("T"))], p("T")),
        },
        "useSyncExternalStore" => {
            let f = |params: Vec<FnParam>, ret: Ty| Ty::Fn {
                params,
                return_ty: Arc::new(ret),
                is_async: false,
                type_params: Some(Vec::new()),
            };
            let subscribe = f(vec![param("on_change", void_fn())], void_fn());
            let get = || f(Vec::new(), p("Snapshot"));
            (
                vec![param("subscribe", subscribe), param("get", get()), optional("get_server", get())],
                p("Snapshot"),
            )
        }
        "useImperativeHandle" => (
            vec![
                param("ref", Ty::UnknownTop),
                param(
                    "init",
                    Ty::Fn {
                        params: Vec::new(),
                        return_ty: Arc::new(Ty::UnknownTop),
                        is_async: false,
                        type_params: Some(Vec::new()),
                    },
                ),
                optional("deps", deps),
            ],
            Ty::Prim(Primitive::Void),
        ),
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

/// What one call of a hook writes, beyond its arguments' types.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallForm {
    /// How many type arguments the call writes.
    pub type_args: usize,
    /// The call writes a type argument that is not a `Nullable` and passes
    /// an argument that is one: `useRef<number>(nullable.none())`.
    pub null_for_plain: bool,
}

/// The signature one call of the hook `name` is checked against under
/// `major`, given the types of its arguments and the form of the call, or
/// `Ty::Unknown` where the call is one of the forms the table leaves to `tsc`:
/// - `useState()` with no argument, whose type is `undefined`, and `useRef()`
///   with none under 18, which declares that form too. 19 does not, so there
///   the call is checked against the row and refused for its missing
///   argument, as `tsc` refuses it (TS2554);
/// - `useRef` given a `Nullable` where its written type argument is not one,
///   which is React's `useRef<T>(initialValue: T | null)` overload (G687),
///   when `nullable` cannot build the `Nullable<T>` 19's result holds. Under
///   18 that overload returns `RefObject<T>` (G741), and under 19 the mutable
///   `RefObject<T | null>`, modeled as `RefObject<Nullable<T>>` (G742);
/// - `useReducer` with a written type argument (TypeScript's parameter is the
///   reducer type under 18, and the action tuple under 19, not the state),
///   with a third argument, or with a reducer that is not a function of two
///   parameters (React's `ReducerWithoutAction` overloads under 18, an empty
///   action tuple under 19).
///
/// A `useState` argument that is a function of no parameters is the lazy
/// form: `S` is what it returns. A `useReducer` reducer that is not generic
/// binds `S` and `A` from its own parameters, as React's types do (18's
/// `ReducerState<R>` is the reducer's state; 19 infers `S` from the reducer
/// and the initial state together), so the initial state is checked against
/// the reducer's state rather than widened first (G688):
/// `useReducer(flip, "light")` with `flip(m: Mode, a: Act) -> Mode` passes.
///
/// `nullable` builds the prelude's `Nullable<T>`, which this table cannot
/// name on its own.
pub fn specialize(
    name: &str,
    sig: Ty,
    args: &[Ty],
    form: CallForm,
    major: u32,
    nullable: &dyn Fn(Ty) -> Option<Ty>,
) -> Ty {
    match name {
        "useState" if args.is_empty() => Ty::Unknown,
        "useImperativeHandle" if form.type_args > 0 => Ty::Unknown,
        "useRef" if args.is_empty() && major == 18 => Ty::Unknown,
        // 18's `useRef<T>(initialValue: T | null): RefObject<T>` (G741), and
        // 19's `RefObject<T | null>`, whose `current` is mutable (G742). The
        // argument has been read as a `Nullable` already, so it is not
        // compared again.
        "useRef" if form.null_for_plain => {
            let held = match major {
                18 => Some(tp(name, "T")),
                _ => nullable(tp(name, "T")),
            };
            match held {
                Some(held) => Ty::Fn {
                    params: vec![param("initial", Ty::Unknown)],
                    return_ty: Arc::new(app("RefObject", vec![held])),
                    is_async: false,
                    type_params: Some(vec![Ident::from("T")]),
                },
                None => Ty::Unknown,
            }
        }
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
            if form.type_args > 0 || args.len() != 2 || !two_params {
                return Ty::Unknown;
            }
            match args.first() {
                Some(Ty::Fn { params, is_async: false, type_params, .. })
                    if type_params.as_ref().is_none_or(|t| t.is_empty())
                        && !params[0].ty.is_unknown()
                        && !params[1].ty.is_unknown() =>
                {
                    reducer_bound(&params[0].ty, &params[1].ty)
                }
                _ => sig,
            }
        }
        _ => sig,
    }
}

/// `useReducer`'s signature with `S` and `A` bound to a reducer's own state
/// and action types.
fn reducer_bound(s: &Ty, a: &Ty) -> Ty {
    let reducer = Ty::Fn {
        params: vec![param("state", s.clone()), param("action", a.clone())],
        return_ty: Arc::new(s.clone()),
        is_async: false,
        type_params: Some(Vec::new()),
    };
    Ty::Fn {
        params: vec![param("reducer", reducer), param("initial", s.clone())],
        return_ty: Arc::new(hook_result(vec![s.clone(), dispatch(a.clone())])),
        is_async: false,
        type_params: Some(Vec::new()),
    }
}

/// What hover says on a name `react` exports that Glyph does not type: a
/// hook the table leaves out, or any hook when the table does not apply to
/// the project. `None` for a name the table types, which hovers as its
/// type, and for a name that is not a hook at all.
pub fn untyped_note(react: &ReactTypes, name: &str) -> Option<String> {
    let modeled = is_table_hook(name);
    if !modeled && !is_unmodeled_hook(name) {
        return None;
    }
    let installed = match react {
        ReactTypes::Absent => "this project has no `@types/react` installed".to_string(),
        ReactTypes::Installed { version } => {
            let major = react.major().map(|m| m.to_string()).unwrap_or_else(|| version.clone());
            format!("this project has {major}")
        }
    };
    let major = react.modeled_major();
    if modeled && major.is_none() {
        return Some(format!(
            "`{name}` is typed by `tsc` only: Glyph models `@types/react` {} and {installed}",
            majors_text()
        ));
    }
    if major.is_some_and(|m| hook_row(name, m).is_some()) {
        return None;
    }
    // The hooks the table holds for the project's major, or for every
    // major when the table does not apply to the project.
    let mut names: Vec<String> = Vec::new();
    for r in HOOK_ROWS.iter().filter(|r| major.is_none_or(|m| r.majors.contains(&m))) {
        let shown = format!("`{}`", r.name);
        if !names.contains(&shown) {
            names.push(shown);
        }
    }
    let from = major.map(|m| m.to_string()).unwrap_or_else(majors_text);
    Some(format!(
        "`{name}` is typed by `tsc` only: Glyph models {} from `@types/react` {from}",
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_ty;

    fn no_nullable(_: Ty) -> Option<Ty> {
        None
    }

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
        for row in HOOK_ROWS.iter().chain(FN_ROWS) {
            for &major in row.majors {
                let ty = hook_ty(row.name, deps(), major).expect("a row has a signature");
                assert_eq!(display_ty(&ty), row.glyph, "{} under {major}", row.name);
            }
        }
    }

    /// Every row is for a modeled major, and no hook has two rows for one
    /// major, so `hook_row` cannot pick between them.
    #[test]
    fn one_row_per_hook_per_major() {
        for &major in MODELED_MAJORS {
            let mut seen: Vec<&str> = Vec::new();
            for row in HOOK_ROWS.iter().filter(|r| r.majors.contains(&major)) {
                assert!(!seen.contains(&row.name), "{} has two rows under {major}", row.name);
                seen.push(row.name);
            }
            assert_eq!(seen.len(), 13, "under {major}");
        }
        for row in HOOK_ROWS {
            assert!(row.majors.iter().all(|m| MODELED_MAJORS.contains(m)), "{}", row.name);
        }
        for row in TYPE_ROWS {
            assert!(row.majors.iter().all(|m| MODELED_MAJORS.contains(m)), "{}", row.name);
        }
    }

    /// The row's arity is its signature's: required parameters, then all.
    #[test]
    fn a_rows_arity_is_its_signatures() {
        for row in HOOK_ROWS.iter().chain(FN_ROWS) {
            let Some(Ty::Fn { params, .. }) = hook_ty(row.name, deps(), row.majors[0]) else {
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
        for row in HOOK_ROWS.iter().chain(FN_ROWS) {
            let Some(Ty::Fn { type_params, .. }) = hook_ty(row.name, deps(), row.majors[0]) else {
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
        assert_eq!(display_ty(&mutable_ref(n.clone())), "MutableRefObject<number>");
        assert_eq!(display_ty(&ref_object(18, n.clone())), "MutableRefObject<number>");
        assert_eq!(display_ty(&ref_object(19, n)), "RefObject<number>");
    }

    /// `RefObject<T>` is the record `{ current: T }` under 19 only: 18
    /// declares it with a `readonly current: T | null`, which is not
    /// modeled.
    #[test]
    fn ref_object_is_transparent_under_19_only() {
        let n = Ty::Prim(Primitive::Number);
        let r = app("RefObject", vec![n.clone()]);
        assert!(transparent_body(&r, 18).is_none());
        let Some(Ty::Record { fields }) = transparent_body(&r, 19) else { panic!() };
        assert_eq!((fields[0].name.as_ref(), &fields[0].ty), ("current", &n));
        for major in [18, 19] {
            assert!(matches!(transparent_body(&mutable_ref(n.clone()), major), Some(Ty::Record { .. })));
        }
    }

    /// `createContext` is typed under both majors and is not a hook (D100):
    /// D84 counts the hook rows, and a function row is not one. Hover gives
    /// it no "typed by `tsc` only" note, since it is not a hook React lists.
    #[test]
    fn create_context_is_typed_and_is_not_a_hook() {
        for major in [18, 19] {
            assert_eq!(typed_row("createContext", major).map(|r| r.glyph), Some("fn(T) -> Context<T>"));
            assert!(hook_row("createContext", major).is_none());
        }
        assert!(!is_table_hook("createContext"));
        assert!(!is_unmodeled_hook("createContext"));
        let v = ReactTypes::Installed { version: "19.3.3".to_string() };
        assert!(untyped_note(&v, "createContext").is_none());
        for row in FN_ROWS {
            assert!(!row.name.starts_with("use"), "{} is named as a hook", row.name);
            assert!(!is_table_hook(row.name), "{} is also a hook row", row.name);
        }
    }

    /// A provider's props are `{ value: T, children?: ? }`: `value` is the
    /// context's `T`, and `children` is not judged.
    #[test]
    fn provider_props_hold_the_contexts_value() {
        let n = Ty::Prim(Primitive::Number);
        assert_eq!(context_arg(&context(n.clone())), Some(&n));
        assert_eq!(display_ty(&provider_props(n.clone())), "ProviderProps<number>");
        for major in [18, 19] {
            let Some(Ty::Record { fields }) = transparent_body(&provider_props(n.clone()), major) else { panic!() };
            assert_eq!((fields[0].name.as_ref(), &fields[0].ty, fields[0].optional), ("value", &n, false));
            assert_eq!((fields[1].name.as_ref(), &fields[1].ty, fields[1].optional), ("children", &Ty::Unknown, true));
        }
    }

    #[test]
    fn majors_18_and_19_are_modeled() {
        let v = |s: &str| ReactTypes::Installed { version: s.to_string() };
        assert_eq!(v("18.3.31").modeled_major(), Some(18));
        assert_eq!(v("19.3.3").modeled_major(), Some(19));
        assert!(!v("17.0.2").modeled());
        assert!(!v("20.0.0").modeled());
        assert!(!ReactTypes::Absent.modeled());
        assert_eq!(
            untyped_note(&v("17.0.2"), "useState").unwrap(),
            "`useState` is typed by `tsc` only: Glyph models `@types/react` 18 and 19 and this project has 17"
        );
        assert!(untyped_note(&v("18.3.31"), "useState").is_none());
        assert!(untyped_note(&v("19.3.3"), "useState").is_none());
        assert!(untyped_note(&v("19.3.3"), "useRef").is_none());
        assert_eq!(
            untyped_note(&v("19.3.3"), "useDebugValue").unwrap(),
            "`useDebugValue` is typed by `tsc` only: Glyph models `useState`, `useReducer`, `useMemo`, `useCallback`, `useRef`, `useContext`, `useId`, `useTransition`, `useDeferredValue`, `useSyncExternalStore`, `useImperativeHandle`, `useEffect`, `useLayoutEffect` from `@types/react` 19"
        );
        assert!(untyped_note(&v("18.3.31"), "useDebugValue").unwrap().ends_with("from `@types/react` 18"));
        assert!(untyped_note(&v("19.3.3"), "useOptimistic").unwrap().starts_with("`useOptimistic` is typed by `tsc` only"));
        assert!(untyped_note(&v("19.3.3"), "useContext").is_none());
        assert!(untyped_note(&v("19.3.3"), "use").is_none());
        assert!(untyped_note(&v("18.3.31"), "createElement").is_none());
    }

    /// `useRef()` is left to `tsc` under 18, which declares it, and checked
    /// against the row under 19, which does not (TS2554).
    #[test]
    fn use_ref_with_no_argument_follows_the_major() {
        let form = CallForm::default();
        assert_eq!(specialize("useRef", hook_ty("useRef", deps(), 18).unwrap(), &[], form, 18, &no_nullable), Ty::Unknown);
        let sig19 = hook_ty("useRef", deps(), 19).unwrap();
        assert_eq!(specialize("useRef", sig19.clone(), &[], form, 19, &no_nullable), sig19);
        let null = CallForm { type_args: 1, null_for_plain: true };
        let sig = hook_ty("useRef", deps(), 19).unwrap();
        assert_eq!(specialize("useRef", sig.clone(), &[Ty::Unknown], null, 19, &no_nullable), Ty::Unknown);
        // G742: 19's overload returns the mutable `RefObject<T | null>`.
        let nullable = |t: Ty| Some(app("Nullable", vec![t]));
        assert_eq!(
            display_ty(&specialize("useRef", sig, &[Ty::Unknown], null, 19, &nullable)),
            "fn(?) -> RefObject<Nullable<T>>"
        );
        let sig = hook_ty("useRef", deps(), 18).unwrap();
        assert_eq!(display_ty(&specialize("useRef", sig, &[Ty::Unknown], null, 18, &no_nullable)), "fn(?) -> RefObject<T>");
    }

    /// A reducer that is not generic binds `S` and `A` from its own
    /// parameters (G688), so the initial state is checked against them.
    #[test]
    fn a_reducer_binds_its_own_state_and_action() {
        let mode = Ty::StringLiteralUnion(vec!["light".into(), "dark".into()]);
        let act = Ty::Prim(Primitive::String);
        let flip = Ty::Fn {
            params: vec![param("m", mode.clone()), param("a", act)],
            return_ty: Arc::new(mode.clone()),
            is_async: false,
            type_params: Some(Vec::new()),
        };
        for major in [18, 19] {
            let sig = hook_ty("useReducer", deps(), major).unwrap();
            let bound = specialize("useReducer", sig, &[flip.clone(), mode.clone()], CallForm::default(), major, &no_nullable);
            assert_eq!(
                display_ty(&bound),
                "fn(fn(\"light\" | \"dark\", string) -> \"light\" | \"dark\", \"light\" | \"dark\") -> [\"light\" | \"dark\", Dispatch<string>]"
            );
        }
    }

    #[test]
    fn the_forms_the_table_leaves_to_tsc_are_undecided() {
        let sig = || hook_ty("useState", deps(), 18).unwrap();
        let form = CallForm::default();
        assert_eq!(specialize("useState", sig(), &[], form, 18, &no_nullable), Ty::Unknown);
        let red = || hook_ty("useReducer", deps(), 18).unwrap();
        let one = Ty::Fn {
            params: vec![param("s", Ty::Prim(Primitive::Number))],
            return_ty: Arc::new(Ty::Prim(Primitive::Number)),
            is_async: false,
            type_params: Some(Vec::new()),
        };
        let n = Ty::Prim(Primitive::Number);
        assert_eq!(specialize("useReducer", red(), &[one, n.clone()], form, 18, &no_nullable), Ty::Unknown);
        let lazy = Ty::Fn {
            params: Vec::new(),
            return_ty: Arc::new(n.clone()),
            is_async: false,
            type_params: Some(Vec::new()),
        };
        let Ty::Fn { params, .. } = specialize("useState", sig(), &[lazy], form, 18, &no_nullable) else { panic!() };
        assert_eq!(display_ty(&params[0].ty), "fn() -> S");
    }
}
