// Ambient prelude declarations: the names a Glyph program may use without an
// import. The emitter references these directly (`par.all`, `print`, `number`,
// the bare `Schema<T>` / `Issue` types), so they are global rather than module
// exports. Behavioral runtime (the real `par`/`print`/`number`) ships
// separately; these are the types `tsc` needs.

/// Structured concurrency helpers (Q18). `all` awaits a list of async values;
/// `all_ok` collapses a list of `Result`s into a `Result` of the list.
declare const par: {
  all<T>(xs: ReadonlyArray<T | Promise<T>>): Promise<Array<Awaited<T>>>;
  all_ok<T, E>(
    xs: ReadonlyArray<import("./std/result").Result<T, E>>,
  ): import("./std/result").Result<Array<T>, E>;
};

/// Print a line to standard output (the prelude logging primitive).
declare function print(message: string): void;

/// Value equality for `==` / `!=` on anything that is not a known primitive.
/// Compares records, tagged unions and arrays by structure, which is what the
/// operator means; `===` alone made it reference equality for those.
declare function __glyph_eq(a: unknown, b: unknown): boolean;

/// The key of a read `c[k]`, bounds-checked against `c` (G30) and handed
/// back unchanged. The emitter writes a read as `c[__glyph_key(c, k)]`, so
/// `tsc` judges the key and types the element exactly as it does the direct
/// read `c[k]` (G576). `K` is the key's own type: the `{} | null |
/// undefined` bound admits every key `c[k]` could be given, so `tsc` reports
/// a bad one at the read as it would directly, and keeps a literal key
/// literal (`t[0]` on a tuple is its first element), which a bare `K`
/// would widen. `const K` would too, but needs TypeScript 5.0, above the
/// 4.9 floor the runtime compiles on.
declare function __glyph_key<K extends {} | null | undefined>(container: unknown, key: K): K;

/// Holds a container that is not a plain name while its key is checked,
/// written `(__glyph$held = c)[__glyph_key(__glyph$held, k)]`, so `c` is
/// evaluated once and before `k` (G576). It is read back before `k` runs.
/// The `$` is one Glyph's lexer refuses in a name (E0002), so a program's own
/// binding can never be the holder (record 217).
declare var __glyph$held: unknown;

/// The key/value pairs of a `for k, v in it` whose iterand type the emitter
/// could not settle statically. An array yields a numeric index, a record a
/// string key, decided at run time.
declare function __glyph_pairs(it: unknown): Iterable<[any, any]>;

/// String reads by code point (G428). The emitter writes `s[i]`, `s.charAt(i)`
/// and `s.slice(a, b)` on a string as these, so no read hands back half of a
/// surrogate pair: a character outside the Basic Multilingual Plane is read
/// whole where it starts, and an index on its second half throws.
declare function __glyph_str_index(s: string, i: number): string;
declare function __glyph_str_char_at(s: string, i: number): string;
declare function __glyph_str_slice(s: string, start: number, end?: number): string;
declare function __glyph_str_substring(s: string, start: number, end?: number): string;

/// Assert a condition (D26 `@doc @run` blocks). A false condition throws,
/// failing the build that runs the doc example.
declare function assert(condition: boolean): void;

/// The `number` prelude namespace (used without an import). `parse` validates a
/// string into a `Result` (the examples match its `Ok`/`Err`).
declare const number: {
  to_string(n: number): string;
  parse(s: string): import("./std/result").Result<number, string>;
};

/// One problem reported by a record/schema parser. `code` classifies the
/// failure so a handler can branch on it without matching the human-readable
/// `message`: `"missing"` for a required field that was absent, `"type"` for a
/// value of the wrong shape, `"refinement"` for a value that passed its base
/// type but failed a `where` predicate, `"unexpected"` for a key the type
/// does not declare, and `"depth"` for a value nested more than 1000 objects
/// and arrays deep, which no generated check walks past (D50; the limit is
/// `MAX_DEPTH` in `std/schema`). It is optional, so an `Issue` built by hand
/// still checks.
///
/// `__GlyphIssue` is the compiler's own name for it (G644). A module that
/// declares its own `Issue` (an issue tracker's core type) is emitted with
/// `__GlyphIssue` wherever the compiler writes the prelude type, so its
/// descriptors keep validating against this one; Glyph source in such a module
/// names it `schema.Issue`. The body sits on `Issue` and the compiler's name is
/// the second one, because `tsc` prints a type by the alias that declares its
/// body: this way its messages and a TypeScript consumer's tooltips still say
/// `Issue[]`, in every module.
type Issue = {
  path: ReadonlyArray<string | number>;
  message: string;
  code?: "missing" | "type" | "refinement" | "unexpected" | "depth";
};
type __GlyphIssue = Issue;

/// A runtime validator for `T`, produced by `T.schema` and consumed by
/// decoders. `parse` validates an `unknown`; `array` lifts a schema to one for
/// arrays of `T`.
type Schema<T> = {
  name: string;
  parse(input: unknown): import("./std/result").Result<T, Array<Issue>>;
  array(): Schema<Array<T>>;
};
