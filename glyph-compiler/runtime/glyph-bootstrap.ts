// Runtime prelude bootstrap. The emitter references a few prelude values
// without an import — `number`, `par`, `print` — so they must exist as globals
// at run time. This module installs them onto `globalThis` as a side effect;
// the `glyph run` entrypoint imports it before invoking the program. The
// matching ambient *types* live in `glyph-prelude.d.ts`, and the reference
// below is what carries them into a compilation that never reads the generated
// tsconfig (a host project importing an emitted module, G122): every emitted
// module imports this file, so the reference puts the prelude types in the
// program wherever the emitted code goes.
/// <reference path="./glyph-prelude.d.ts" />

import { type Result, Ok, Err } from "./std/result";

const number = {
  to_string(n: number): string {
    return String(n);
  },
  parse(s: string): Result<number, string> {
    if (s.trim() === "") {
      return Err("not a number");
    }
    const n = Number(s);
    return Number.isNaN(n) ? Err("not a number") : Ok(n);
  },
};


function print(message: string): void {
  console.log(message);
}

/**
 * Value equality for `==` and `!=`.
 *
 * Glyph's `==` is a value comparison, which is what the operator has always
 * been documented to mean. Emitting `===` made it a *reference* comparison the
 * moment either side was a record, a tagged union, or an array, so
 * `Some("a") == Some("a")` was false, silently, with no diagnostic. The same
 * expression written as an `@example` compared structurally and passed, so a
 * test could report that code worked while the code did not.
 *
 * `===` first, so primitives and identical references cost nothing. Function
 * properties are skipped: a value's methods (a `Result`'s `map`, say) are
 * behaviour rather than data, and they differ per instance.
 */
// A bounds-checked array read (G30).
//
// `xs[i]` is typed `T`, and out of range JavaScript hands back `undefined`,
// which then travels until something dereferences it and fails somewhere else
// entirely. Rust's `xs[i]` tells the same lie in the type and panics at the bad
// index; this makes Glyph do the same, so the failure names the mistake instead
// of describing its consequence three frames later.
//
// Only arrays are checked. Anything else (a record used as a map, a string)
// passes straight through, because reading a key that may be absent is already
// E0224 at compile time.
//
// The check returns the key, and the emitter writes the read as
// `c[__glyph_key(c, k)]`, so `tsc` sees the direct read `c[k]` and accepts and
// types exactly what it would (G576). A container that is not a plain name is
// held in `__glyph$held` first, so it is evaluated once and before the key.
function __glyph_key<K>(container: unknown, key: K): K {
  if (Array.isArray(container) && typeof key === "number") {
    if (!Number.isInteger(key) || key < 0 || key >= container.length) {
      throw new RangeError(
        `index ${key} is out of range for an array of length ${container.length}`,
      );
    }
  }
  return key;
}

// `==` compares by structure (D42). A value that refers back to itself
// compares as far as the structure goes: a pair already being compared counts
// as equal, so two cyclic values of the same shape are equal and the
// comparison ends (G815).
//
// The first 64 levels recurse, so a comparison that never goes that deep does
// exactly what it did before. Below that, `__glyph_eq_deep` walks the rest
// with a stack of its own, so no depth overflows the call stack: two equal
// values 3000 levels deep compare `true` (G378), and so does a host handle
// whose internals form a long chain, such as a timer in a list of thousands
// (G272).
function __glyph_eq(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) {
    return false;
  }
  return __glyph_eq_parts(a, b, 1);
}

function __glyph_eq_at(a: unknown, b: unknown, depth: number): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) {
    return false;
  }
  if (depth < 64) return __glyph_eq_parts(a, b, depth + 1);
  return __glyph_eq_deep(a, b);
}

function __glyph_eq_parts(a: object, b: object, next: number): boolean {
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    return a.every((x, i) => __glyph_eq_at(x, b[i], next));
  }
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  const ak = Object.keys(ao).filter((k) => typeof ao[k] !== "function");
  const bk = Object.keys(bo).filter((k) => typeof bo[k] !== "function");
  if (ak.length !== bk.length) return false;
  return ak.every(
    (k) => Object.prototype.hasOwnProperty.call(bo, k) && __glyph_eq_at(ao[k], bo[k], next),
  );
}

// The same comparison as `__glyph_eq_parts`, part for part and in the same
// order, with the pairs still to compare on a stack instead of the call stack.
//
// A pair met a second time counts as equal. Every pair met before is either
// still being compared, so it lies on the path to this one and the cycle rule
// above applies, or it has been compared and found equal, since the first
// unequal pair ends the whole comparison. So the answer is the one the
// recursive walk gives, on every value.
function __glyph_eq_deep(a: object, b: object): boolean {
  const seen = new Map<object, object[]>();
  const stack: unknown[] = [a, b];
  while (stack.length > 0) {
    const y = stack.pop();
    const x = stack.pop();
    if (x === y) continue;
    if (typeof x !== "object" || typeof y !== "object" || x === null || y === null) {
      return false;
    }
    const met = seen.get(x);
    if (met === undefined) {
      seen.set(x, [y]);
    } else if (met.includes(y)) {
      continue;
    } else {
      met.push(y);
    }
    // Pushed last first, so the parts are compared in the order the
    // recursive walk compares them.
    if (Array.isArray(x) || Array.isArray(y)) {
      if (!Array.isArray(x) || !Array.isArray(y) || x.length !== y.length) return false;
      for (let i = x.length - 1; i >= 0; i--) {
        // `every` skips a hole in the left array; so does this.
        if (i in x) stack.push(x[i], y[i]);
      }
      continue;
    }
    const xo = x as Record<string, unknown>;
    const yo = y as Record<string, unknown>;
    const xk = Object.keys(xo).filter((k) => typeof xo[k] !== "function");
    const yk = Object.keys(yo).filter((k) => typeof yo[k] !== "function");
    if (xk.length !== yk.length) return false;
    for (const k of xk) {
      if (!Object.prototype.hasOwnProperty.call(yo, k)) return false;
    }
    for (let i = xk.length - 1; i >= 0; i--) stack.push(xo[xk[i]], yo[xk[i]]);
  }
  return true;
}

// String reads by code point (G428). A string is a sequence of UTF-16 code
// units and an index counts units, but no read hands back half of a
// surrogate pair: the half reads as a character until it is written out.
// At an index where a character outside the Basic Multilingual Plane
// starts, a read gives the whole character, two units long. An index on its
// second half throws, as an array read past the end does (G30), because no
// character starts there.
function __glyph_inside_pair(s: string, i: number): boolean {
  if (i <= 0 || i >= s.length) return false;
  const hi = s.charCodeAt(i - 1);
  const lo = s.charCodeAt(i);
  return hi >= 0xd800 && hi <= 0xdbff && lo >= 0xdc00 && lo <= 0xdfff;
}

// The character that starts at unit `i`, an integer in range.
function __glyph_char_from(s: string, i: number, read: string): string {
  if (__glyph_inside_pair(s, i)) {
    throw new RangeError(
      `${read}: index ${i} is the second half of a character that takes two UTF-16 code units, which starts at ${i - 1}; string.char_at answers None here`,
    );
  }
  return __glyph_inside_pair(s, i + 1) ? s.slice(i, i + 2) : s[i];
}

// `s[i]`. Out of range it reads what it read before.
function __glyph_str_index(s: string, i: number): string {
  if (!Number.isInteger(i) || i < 0 || i >= s.length) return s[i];
  return __glyph_char_from(s, i, "s[i]");
}

// `s.charAt(i)`, with `charAt`'s own reading of `i`: truncated, `NaN` as 0,
// and `""` out of range.
function __glyph_str_char_at(s: string, i: number): string {
  const n = Math.trunc(Number(i)) || 0;
  if (n < 0 || n >= s.length) return "";
  return __glyph_char_from(s, n, "s.charAt(i)");
}

// `s.slice(start, end)` on a string: `string.slice` in `std/string`, which
// cuts only between characters. The bootstrap keeps its own copy because it
// imports no module a program has not staged; the two are checked against
// each other by the code-point tests.
function __glyph_str_slice(s: string, start: number, end?: number): string {
  const out = s.slice(start, end);
  if (out.length === 0) return out;
  const bound = (x: number): number => {
    const n = Math.trunc(Number(x)) || 0;
    return n < 0 ? Math.max(s.length + n, 0) : Math.min(n, s.length);
  };
  const to = end === undefined ? s.length : bound(end);
  for (const [name, i] of [["start", bound(start)], ["end", to]] as const) {
    if (__glyph_inside_pair(s, i)) {
      throw new RangeError(
        `slice: ${name} ${i} falls between the two halves of a character that takes two UTF-16 code units; cut at ${i - 1} or ${i + 1}`,
      );
    }
  }
  return out;
}

// `s.substring(start, end)` on a string, cutting only between characters as
// `__glyph_str_slice` does (G919). `substring` reads its bounds its own way
// (negative and `NaN` as 0, past the end as the length, swapped when the
// start is the larger), and a bound that lands between the two halves of a
// pair throws a `RangeError` naming it.
function __glyph_str_substring(s: string, start: number, end?: number): string {
  const out = s.substring(start, end);
  if (out.length === 0) return out;
  const bound = (x: number): number => Math.min(Math.max(Math.trunc(Number(x)) || 0, 0), s.length);
  const a = bound(start);
  const b = end === undefined ? s.length : bound(end);
  for (const i of [Math.min(a, b), Math.max(a, b)]) {
    if (__glyph_inside_pair(s, i)) {
      throw new RangeError(
        `substring: bound ${i} falls between the two halves of a character that takes two UTF-16 code units; cut at ${i - 1} or ${i + 1}`,
      );
    }
  }
  return out;
}

// The key/value pairs of `for k, v in it`, chosen by what `it` actually is.
//
// An array's pairs are `it.entries()`, whose index is a NUMBER; a record's are
// `Object.entries(it)`, whose key is a STRING. The emitter picks between them
// from the iterand's static type and used to fall back to the record form when
// that type was unknown, which is a silent miscompile: the loop index arrived
// as a string, so `index + 1` computed `"01"` in a build reporting no
// diagnostics and a clean `tsc --strict`. A value whose type Glyph cannot see
// (the `Ok` payload of a generic record's `parse`, for one) took that path.
//
// The compiler cannot always know the shape. The runtime always can, so when
// the static type does not settle it, this decides. Typed iterands keep their
// direct `.entries()` / `Object.entries(...)` emit and never reach here.
function __glyph_pairs(it: unknown): Iterable<[unknown, unknown]> {
  if (Array.isArray(it)) {
    return it.entries() as Iterable<[unknown, unknown]>;
  }
  return Object.entries(it as Record<string, unknown>) as Iterable<[unknown, unknown]>;
}

function assert(condition: boolean): void {
  if (!condition) {
    throw new Error("assertion failed");
  }
}

const g = globalThis as unknown as Record<string, unknown>;
g.number = number;
g.print = print;
g.assert = assert;
g.__glyph_eq = __glyph_eq;
g.__glyph_key = __glyph_key;
g["__glyph$held"] = undefined;
g.__glyph_pairs = __glyph_pairs;
g.__glyph_str_index = __glyph_str_index;
g.__glyph_str_char_at = __glyph_str_char_at;
g.__glyph_str_slice = __glyph_str_slice;
g.__glyph_str_substring = __glyph_str_substring;
