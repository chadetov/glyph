// The Glyph `Option` type and its constructors.
//
// Same flat tagged wire format as `Result` (see `result.ts`): a match on an
// `Option` switches on `.tag`, and a `Some` payload is read from `.value`.

export type Option<T> =
  | { tag: "Some"; value: T }
  | { tag: "None" };

/// Construct a present value.
export function Some<T>(value: T): Option<T> {
  return { tag: "Some", value };
}

/// The absent value. A single shared object — `None` carries no payload.
export const None: Option<never> = { tag: "None" };

/// A read that may be absent, as an `Option` (D102): `undefined` becomes
/// `None`, and anything else becomes `Some(value)`. The test is
/// `=== undefined`, never truthiness, so `0`, `""` and `false` are `Some`.
/// The checker takes only an optional field read or a `?.` chain here.
export function from_optional<T>(v: T | undefined): Option<T> {
  return v === undefined ? None : Some(v);
}
