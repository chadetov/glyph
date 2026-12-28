//! The members a built-in JavaScript value has, for the member reads Glyph
//! checks on them (G288).
//!
//! An `Array<T>` emits as a JavaScript array, a `string` as a JavaScript
//! string, a `number` as a JavaScript number, a `bigint` as a JavaScript
//! bigint and a `bool` as a JavaScript boolean, so a member read on one
//! (`xs.length`, `mut xs.push(x)`, `s.toUpperCase()`, `n.toFixed(2)`) is legal
//! exactly when TypeScript's library declares the member. Nothing in Glyph declares these types, so before this table a
//! misspelled member (`xs.lenght`) was checked by `tsc` alone: `glyph check
//! --no-tsc` passed it and the editor showed nothing, where the same typo on a
//! record is E0210 with the record's fields listed.
//!
//! The lists are the property names of TypeScript's apparent type for
//! `string[]`, `string`, `number`, `boolean` and `bigint` under `lib: ["esnext", "dom"]`, plus
//! the members every object inherits from `Object` (`hasOwnProperty`,
//! `constructor`, ...), which `tsc` also accepts on each. Read with TypeScript 6.0.3's checker API
//! (`getPropertiesOfType(getApparentType(t))`), not written from memory.
//!
//! The emitted tsconfig asks for `es2022` (`glyph-cli/src/runtime.rs`), and the
//! table is deliberately the larger `esnext` set. A project that builds against
//! its own newer `lib` may legitimately call `xs.toSorted()` or `xs.findLast`,
//! and refusing those here would reject a program its own `tsc` accepts. A
//! member newer than the library a build targets is still refused, by `tsc`,
//! which is where a library-version question belongs; what this table exists
//! to catch is a name no JavaScript array or string has at all.

/// A built-in receiver whose member set Glyph checks a read against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinReceiver {
    /// `Array<T>`, emitted as a JavaScript array.
    Array,
    /// `string`, a string-literal union, or a refinement of `string`, all
    /// emitted as a JavaScript string.
    String,
    /// `number`, and `int`, which the checker holds as a `number`.
    Number,
    /// `bigint` (D38), emitted as a JavaScript bigint. Its members are
    /// TypeScript's `BigInt` interface plus `Object`'s, so `n.toFixed(2)`,
    /// a number's member, is refused on one (G500).
    BigInt,
    /// `bool`, emitted as a JavaScript boolean. Its members are TypeScript's
    /// `Boolean` interface (only `valueOf`) plus `Object`'s, so `b.nope` and
    /// `b.to_string()` are refused on one (G431), and the relation reads the
    /// same list to compare a `bool` with an interface (G502).
    Bool,
}

impl BuiltinReceiver {
    /// Every member the receiver has, sorted, so the list a diagnostic carries
    /// is stable and a reader can scan it.
    pub fn members(self) -> &'static [&'static str] {
        match self {
            BuiltinReceiver::Array => ARRAY_MEMBERS,
            BuiltinReceiver::String => STRING_MEMBERS,
            BuiltinReceiver::Number => NUMBER_MEMBERS,
            BuiltinReceiver::BigInt => BIGINT_MEMBERS,
            BuiltinReceiver::Bool => BOOLEAN_MEMBERS,
        }
    }

    /// The receiver's members that not every object has: its own, less
    /// `Object.prototype`'s, which TypeScript gives a record too. A record
    /// that lacks one of these is never this receiver (G843).
    pub fn own_members(self) -> impl Iterator<Item = &'static str> {
        self.members().iter().copied().filter(|m| !OBJECT_MEMBERS.contains(m))
    }

    /// Whether `name` is one of the receiver's members.
    pub fn has(self, name: &str) -> bool {
        self.members().binary_search(&name).is_ok()
    }

    /// What the value is at runtime, in the words the help uses.
    pub fn runtime_name(self) -> &'static str {
        match self {
            BuiltinReceiver::Array => "a JavaScript array",
            BuiltinReceiver::String => "a JavaScript string",
            BuiltinReceiver::Number => "a JavaScript number",
            BuiltinReceiver::BigInt => "a JavaScript bigint",
            BuiltinReceiver::Bool => "a JavaScript boolean",
        }
    }

    /// The standard-library module holding Glyph's functions over the value,
    /// or `None` when the standard library has none (a `bigint`, a `bool`).
    pub fn std_module(self) -> Option<&'static str> {
        match self {
            BuiltinReceiver::Array => Some("std/array"),
            BuiltinReceiver::String => Some("std/string"),
            BuiltinReceiver::Number => Some("std/math"),
            BuiltinReceiver::BigInt | BuiltinReceiver::Bool => None,
        }
    }

    /// Every method the receiver has, sorted by name, with the signature
    /// generated from TypeScript's library (G312). The members not here are
    /// its data properties: `length` on an array and a string, and
    /// `constructor` on all five.
    pub fn methods(self) -> &'static [BuiltinMethod] {
        match self {
            BuiltinReceiver::Array => crate::builtin_methods::ARRAY_METHODS,
            BuiltinReceiver::String => crate::builtin_methods::STRING_METHODS,
            BuiltinReceiver::Number => crate::builtin_methods::NUMBER_METHODS,
            BuiltinReceiver::BigInt => crate::builtin_methods::BIGINT_METHODS,
            BuiltinReceiver::Bool => crate::builtin_methods::BOOLEAN_METHODS,
        }
    }

    /// The method `name`, when the receiver has a method by that name.
    pub fn method(self, name: &str) -> Option<&'static BuiltinMethod> {
        let methods = self.methods();
        methods
            .binary_search_by(|m| m.name.cmp(name))
            .ok()
            .map(|i| &methods[i])
    }
}

/// A method of a built-in receiver and the signature TypeScript's library
/// declares for it (G312).
///
/// The rows live in `builtin_methods.rs`, which is generated: the script
/// `scripts/check_builtin_members.py --write` asks the pinned TypeScript's
/// checker for every method of `Array<T>`, `String`, `Number`, `BigInt` and `Object`
/// and writes one row each, and CI runs the same script without `--write`
/// and fails when the committed file differs from what it would write. A
/// hand-kept table would be the one part of this receiver model nobody reads
/// from TypeScript, and the first library release that changes a signature
/// would make it wrong in silence.
///
/// The mapping from a TypeScript signature to a row is the script's, and its
/// rules are these, all chosen so a row can never refuse a call `tsc`
/// accepts:
///
/// - A method with more than one signature, a `this` type anywhere in it, or
///   a type predicate is `Untyped`, with the reason. Its call stays
///   `Unknown`, as every built-in method call was before G312.
/// - A rest parameter (`push(...items: T[])`) is the row's `rest`, and each
///   argument past the fixed parameters is checked against its element type
///   (G492). A set of overloads holding one (`splice`) is a single row when
///   the merge is exact: the argument counts the overloads accept join into
///   one range, and a position keeps a type only where every overload that
///   has it agrees, so a call the row refuses is one every overload of that
///   count refuses. Other overload sets stay `Untyped`.
/// - On `Array<T>`, a `this` that is only the return type (`fill`, `sort`,
///   `copyWithin`) is `T[]`, the receiver's own type.
/// - A parameter or a return type that is not one of the shapes
///   [`MethodTy`] spells is `Unknown`: a union (`string | RegExp`), `any`, a
///   callback, a type parameter of the method itself (`map`'s `U`), and
///   `T | undefined`, which `at`, `pop` and `find` return and which Glyph
///   cannot spell, having no `undefined` (D45).
/// - An optional parameter (`fromIndex?: number`) is optional in the row, so
///   the arity check is TypeScript's: the required ones set the floor, the
///   whole list the ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinMethod {
    pub name: &'static str,
    /// Whether a call changes the receiver in place (G380, D5): `push`,
    /// `sort` and the seven others on an array, nothing on a string or a
    /// number. `lib.d.ts` carries no such marker, so the split is the
    /// script's `MUTATING` set, written by hand and held to two gates: every
    /// method is classified exactly once, and node confirms the array split
    /// by calling each method on a fresh array. A mutating call stands only
    /// as the whole call of a `mut` statement (E0240); `mut` before a call
    /// that changes nothing is E0241.
    pub mutates: bool,
    /// Whether a call can answer `undefined` or `null` (G392, D56): some
    /// overload's return type in TypeScript's library holds one of them
    /// (`find`, `at`, `findLast`, `pop`, `shift` on an array; `at`,
    /// `codePointAt`, `match` on a string). Read off the declarations by the
    /// script, not written by hand. A call to one is E0242, except `pop` and
    /// `shift`, which change the array and are E0240's.
    pub absent: bool,
    /// The member's `@deprecated` tag in TypeScript's library, with what to
    /// write instead (G389, E0244). The tag's text is read off the
    /// declarations; the replacement is the script's `DEPRECATED_REPLACEMENT`,
    /// held to the tags and to node. `None` for every member TypeScript does
    /// not deprecate.
    pub deprecated: Option<Deprecated>,
    /// Whether the receiver has the method under the library the emitted
    /// tsconfig names (`lib: ["es2022", "dom"]`, `glyph-cli/src/runtime.rs`).
    /// The table is `esnext` on purpose (see the module docs), so the checker
    /// reads nothing here; signature search does (G561), because a method
    /// newer than the target library (`toSorted`, `isWellFormed`) is refused
    /// by `tsc` with TS2550 in every Glyph project. Generated by the script
    /// from the pinned TypeScript, never written by hand.
    pub in_target_lib: bool,
    pub sig: MethodSig,
}

/// A member TypeScript's library marks `@deprecated` (G389, E0244).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deprecated {
    /// The tag's text, verbatim: "A legacy feature for browser compatibility".
    pub tag: &'static str,
    pub replacement: Replacement,
}

/// What E0244's help writes in place of a deprecated member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacement {
    /// The same call under another name, which the language defines as the
    /// same function: `trimLeft` is `trimStart`.
    Rename(&'static str),
    /// `substr(start, length)`, which is `slice(start, start + length)` for
    /// a start and a length that are whole numbers of zero or more.
    Slice,
    /// An HTML method: `s.bold()` builds `<b>s</b>`, and `s.link(url)`
    /// builds `<a href="url">s</a>` with each `"` in `url` written `&quot;`.
    Markup {
        tag: &'static str,
        attr: Option<&'static str>,
    },
}

/// What the checker knows about a built-in method's call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodSig {
    /// One signature, with every position mapped or `Unknown`.
    Typed {
        params: &'static [MethodParam],
        ret: MethodTy,
    },
    /// One signature ending in a rest parameter: the fixed parameters, then
    /// any number of arguments of type `rest` (G492).
    Rest {
        params: &'static [MethodParam],
        rest: MethodTy,
        ret: MethodTy,
    },
    /// A signature the mapping rules leave alone, and why.
    Untyped(Untyped),
}

/// Why a method's call is left `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untyped {
    /// More than one signature (`concat`, `replace`, `split`): which one a
    /// call picks is TypeScript's overload resolution, which Glyph does not
    /// repeat.
    Overloads,
    /// A `this` parameter or a `this` type (`sort` and `fill` return `this`,
    /// `flat` takes `this: A`).
    ThisType,
    /// A type predicate (`value is S`).
    Predicate,
}

/// One parameter of a typed built-in method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodParam {
    pub ty: MethodTy,
    pub optional: bool,
}

/// A required parameter, for the generated rows.
pub const fn req(ty: MethodTy) -> MethodParam {
    MethodParam { ty, optional: false }
}

/// An optional parameter, for the generated rows.
pub const fn opt(ty: MethodTy) -> MethodParam {
    MethodParam { ty, optional: true }
}

/// The TypeScript types a built-in method's row can spell. Anything else is
/// `Unknown`, which never refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodTy {
    Unknown,
    Number,
    /// `bigint` (D38): what `valueOf` on a bigint returns.
    BigInt,
    String,
    Bool,
    Void,
    /// The array's element type, `T` in `Array<T>`.
    Elem,
    /// `X[]`.
    ArrayOf(&'static MethodTy),
}

/// `Object.prototype`'s members, which every object has, a record included.
const OBJECT_MEMBERS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// A function value's members: TypeScript's `Function` interface under
/// `esnext` (`apply`, `bind`, `call`, `length`, `name` and the rest), plus
/// `Object`'s. `tsc` reads a function type's members off `Function`, so a
/// record whose required fields are all among these may hold a function, and
/// one that requires any other field never does (G898).
const FUNCTION_MEMBERS: &[&str] = &[
    "apply",
    "arguments",
    "bind",
    "call",
    "caller",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "length",
    "name",
    "propertyIsEnumerable",
    "prototype",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// Whether every function value has the member `name` (G898).
pub fn function_has(name: &str) -> bool {
    FUNCTION_MEMBERS.binary_search(&name).is_ok()
}

/// `Array<T>`'s members: `Array.prototype` under `esnext`, plus `Object`'s.
const ARRAY_MEMBERS: &[&str] = &[
    "at",
    "concat",
    "constructor",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "isPrototypeOf",
    "join",
    "keys",
    "lastIndexOf",
    "length",
    "map",
    "pop",
    "propertyIsEnumerable",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toLocaleString",
    "toReversed",
    "toSorted",
    "toSpliced",
    "toString",
    "unshift",
    "valueOf",
    "values",
    "with",
];

/// `string`'s members: `String.prototype` under `esnext`, plus `Object`'s.
const STRING_MEMBERS: &[&str] = &[
    "anchor",
    "at",
    "big",
    "blink",
    "bold",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "concat",
    "constructor",
    "endsWith",
    "fixed",
    "fontcolor",
    "fontsize",
    "hasOwnProperty",
    "includes",
    "indexOf",
    "isPrototypeOf",
    "isWellFormed",
    "italics",
    "lastIndexOf",
    "length",
    "link",
    "localeCompare",
    "match",
    "matchAll",
    "normalize",
    "padEnd",
    "padStart",
    "propertyIsEnumerable",
    "repeat",
    "replace",
    "replaceAll",
    "search",
    "slice",
    "small",
    "split",
    "startsWith",
    "strike",
    "sub",
    "substr",
    "substring",
    "sup",
    "toLocaleLowerCase",
    "toLocaleString",
    "toLocaleUpperCase",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "toWellFormed",
    "trim",
    "trimEnd",
    "trimLeft",
    "trimRight",
    "trimStart",
    "valueOf",
];

/// `number`'s members: `Number.prototype` under `esnext`, plus `Object`'s.
const NUMBER_MEMBERS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toExponential",
    "toFixed",
    "toLocaleString",
    "toPrecision",
    "toString",
    "valueOf",
];

/// `bool`'s members: `Boolean.prototype` under `esnext` (only `valueOf`),
/// plus `Object`'s.
const BOOLEAN_MEMBERS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// `bigint`'s members: `BigInt.prototype` under `esnext`, plus `Object`'s.
const BIGINT_MEMBERS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// `has` binary-searches, so a list out of order answers "no member" for
    /// a member that is there: a false E0210 on correct code.
    #[test]
    fn member_lists_are_sorted_and_unique() {
        for r in [BuiltinReceiver::Array, BuiltinReceiver::String, BuiltinReceiver::Number, BuiltinReceiver::BigInt, BuiltinReceiver::Bool] {
            let m = r.members();
            assert!(m.windows(2).all(|w| w[0] < w[1]), "{r:?} is not sorted and unique");
        }
        assert!(FUNCTION_MEMBERS.windows(2).all(|w| w[0] < w[1]), "FUNCTION_MEMBERS is not sorted and unique");
        assert!(OBJECT_MEMBERS.iter().all(|m| function_has(m)), "a function has every member an object has");
    }

    /// The method rows and the member lists are read from TypeScript by two
    /// probes, so they are compared here: every member is a method or one of
    /// the data properties, and every method is a member. A member missing
    /// from the rows would be read without E0234 and called as `Unknown`; a
    /// row that is not a member could never be reached, which says the two
    /// were generated from different libraries. `method` binary-searches, so
    /// the rows are sorted as well.
    #[test]
    fn method_rows_are_the_members_less_the_data_properties() {
        for r in [BuiltinReceiver::Array, BuiltinReceiver::String, BuiltinReceiver::Number, BuiltinReceiver::BigInt, BuiltinReceiver::Bool] {
            let rows = r.methods();
            assert!(rows.windows(2).all(|w| w[0].name < w[1].name), "{r:?} rows are not sorted and unique");
            for m in rows {
                assert!(r.has(m.name), "{r:?}: `{}` is a method row and not a member", m.name);
            }
            for name in r.members() {
                let property = matches!(*name, "length" | "constructor");
                assert_eq!(r.method(name).is_some(), !property, "{r:?}: `{name}`");
            }
        }
    }

    /// The `mutates` column (G380): exactly the nine array methods, and
    /// nothing on a string or a number. The script that writes the rows
    /// holds the split against node; this pins what the checker reads.
    #[test]
    fn exactly_nine_array_methods_mutate() {
        let mutating: Vec<&str> = BuiltinReceiver::Array
            .methods()
            .iter()
            .filter(|m| m.mutates)
            .map(|m| m.name)
            .collect();
        assert_eq!(
            mutating,
            ["copyWithin", "fill", "pop", "push", "reverse", "shift", "sort", "splice", "unshift"]
        );
        for r in [BuiltinReceiver::String, BuiltinReceiver::Number, BuiltinReceiver::BigInt, BuiltinReceiver::Bool] {
            assert!(r.methods().iter().all(|m| !m.mutates), "{r:?}");
        }
    }

    /// The `absent` column (G392, D56): read off `lib.d.ts`, so this pins
    /// the set TypeScript 6.0.3 gives. E0242 refuses every non-mutating one;
    /// `pop` and `shift` are E0240's.
    #[test]
    fn absent_rows_are_the_ones_typescript_declares() {
        let absent = |r: BuiltinReceiver| -> Vec<&str> {
            r.methods().iter().filter(|m| m.absent).map(|m| m.name).collect()
        };
        assert_eq!(absent(BuiltinReceiver::Array), ["at", "find", "findLast", "pop", "shift"]);
        assert_eq!(absent(BuiltinReceiver::String), ["at", "codePointAt", "match"]);
        assert!(absent(BuiltinReceiver::Number).is_empty());
        assert!(absent(BuiltinReceiver::BigInt).is_empty());
        assert!(absent(BuiltinReceiver::Bool).is_empty());
    }

    /// The `deprecated` column (G389, E0244): read off `lib.d.ts`, so this
    /// pins the 16 string members TypeScript 6.0.3 marks `@deprecated`, and
    /// the two whose tag names a replacement.
    #[test]
    fn deprecated_rows_are_the_ones_typescript_marks() {
        let deprecated = |r: BuiltinReceiver| -> Vec<&str> {
            r.methods().iter().filter(|m| m.deprecated.is_some()).map(|m| m.name).collect()
        };
        assert_eq!(
            deprecated(BuiltinReceiver::String),
            [
                "anchor", "big", "blink", "bold", "fixed", "fontcolor", "fontsize", "italics", "link", "small",
                "strike", "sub", "substr", "sup", "trimLeft", "trimRight",
            ]
        );
        assert!(deprecated(BuiltinReceiver::Array).is_empty());
        assert!(deprecated(BuiltinReceiver::Number).is_empty());
        assert!(deprecated(BuiltinReceiver::BigInt).is_empty());
        let named: Vec<_> = BuiltinReceiver::String
            .methods()
            .iter()
            .filter_map(|m| Some((m.name, m.deprecated?)))
            .filter(|(_, d)| d.tag.contains("Use `"))
            .map(|(name, d)| (name, d.replacement))
            .collect();
        assert_eq!(
            named,
            [("trimLeft", Replacement::Rename("trimStart")), ("trimRight", Replacement::Rename("trimEnd"))]
        );
    }

    #[test]
    fn common_members_are_present() {
        for name in ["length", "push", "map", "filter", "join", "toSorted", "hasOwnProperty"] {
            assert!(BuiltinReceiver::Array.has(name), "{name}");
        }
        for name in ["length", "toUpperCase", "split", "replaceAll", "trim", "valueOf"] {
            assert!(BuiltinReceiver::String.has(name), "{name}");
        }
        for name in ["toFixed", "toPrecision", "toString", "valueOf"] {
            assert!(BuiltinReceiver::Number.has(name), "{name}");
        }
        assert!(!BuiltinReceiver::Number.has("length"));
        for name in ["toString", "toLocaleString", "valueOf"] {
            assert!(BuiltinReceiver::BigInt.has(name), "{name}");
        }
        // A number's formatting members are not a bigint's (G500).
        for name in ["toFixed", "toPrecision", "toExponential"] {
            assert!(!BuiltinReceiver::BigInt.has(name), "{name}");
        }
        assert!(!BuiltinReceiver::Array.has("lenght"));
        assert!(!BuiltinReceiver::String.has("toUppercase"));
    }
}
