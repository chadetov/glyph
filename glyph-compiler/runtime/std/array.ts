// std/array — list helpers. Thin wrappers over native Array methods so the
// runtime behavior matches the Glyph stdlib signatures; `find` returns the
// prelude `Option` rather than `undefined`.

import { type Option, Some, None } from "./option";
import { type Result, Ok } from "./result";

export function find<T>(xs: ReadonlyArray<T>, predicate: (x: T) => boolean): Option<T> {
  for (const x of xs) {
    if (predicate(x)) {
      return Some(x);
    }
  }
  return None;
}

/// The last element `predicate` accepts, or `None`. `find` searched from the
/// end: the `Option` spelling of `xs.findLast(f)`, which answers `undefined`
/// (G392, D56).
export function find_last<T>(xs: ReadonlyArray<T>, predicate: (x: T) => boolean): Option<T> {
  for (let i = xs.length - 1; i >= 0; i--) {
    const x = xs[i] as T;
    if (predicate(x)) {
      return Some(x);
    }
  }
  return None;
}

export function filter<T>(xs: ReadonlyArray<T>, predicate: (x: T) => boolean): Array<T> {
  return xs.filter(predicate);
}

export function map<T, U>(xs: ReadonlyArray<T>, f: (x: T) => U): Array<U> {
  return xs.map(f);
}

export function zip<A, B, C>(
  a: ReadonlyArray<A>,
  b: ReadonlyArray<B>,
  combine: (a: A, b: B) => C,
): Array<C> {
  const n = Math.min(a.length, b.length);
  const out: Array<C> = [];
  for (let i = 0; i < n; i++) {
    out.push(combine(a[i], b[i]));
  }
  return out;
}

/// The element at `i`, or `None` when there is no such element. The safe
/// counterpart to `xs[i]`, which is typed `T` and throws out of range (G30).
/// Reach for this when the index may be out of bounds and the absence is
/// something the program handles rather than a bug.
export function get<T>(xs: ReadonlyArray<T>, i: number): Option<T> {
  if (!Number.isInteger(i) || i < 0 || i >= xs.length) {
    return None;
  }
  return Some(xs[i] as T);
}

export function len<T>(xs: ReadonlyArray<T>): number {
  return xs.length;
}

// `push`/`concat`/`reverse` are value-oriented: they return a new array and
// never mutate the input. In-place mutation is the `mut xs.push(x)` statement.
export function push<T>(xs: ReadonlyArray<T>, x: T): Array<T> {
  return [...xs, x];
}

export function concat<T>(a: ReadonlyArray<T>, b: ReadonlyArray<T>): Array<T> {
  return [...a, ...b];
}

export function reverse<T>(xs: ReadonlyArray<T>): Array<T> {
  return [...xs].reverse();
}

export function slice<T>(xs: ReadonlyArray<T>, start: number, end?: number): Array<T> {
  return xs.slice(start, end);
}

export function any<T>(xs: ReadonlyArray<T>, predicate: (x: T) => boolean): boolean {
  return xs.some(predicate);
}

// `true` for an empty array; stops at the first element the predicate rejects.
export function all<T>(xs: ReadonlyArray<T>, predicate: (x: T) => boolean): boolean {
  return xs.every(predicate);
}

// `contains` uses primitive value equality (`===`); for records, prefer
// `any(xs, x => ...)` with an explicit comparison.
export function contains<T>(xs: ReadonlyArray<T>, value: T): boolean {
  return xs.includes(value);
}

// `sort` is value-oriented: it returns a new sorted array and never mutates the
// input. `compare(a, b)` returns a negative number if `a` sorts before `b`.
export function sort<T>(xs: ReadonlyArray<T>, compare: (a: T, b: T) => number): Array<T> {
  return [...xs].sort(compare);
}

// `fold` is TS `reduce` with the argument order the rest of this module uses:
// the collection first, the seed second, the callback last, so it reads like
// `map(xs, f)` and `sort(xs, compare)`. The callback takes `(acc, x)` only —
// there is no index and no source-array argument.
export function fold<T, A>(xs: ReadonlyArray<T>, init: A, f: (acc: A, x: T) => A): A {
  return xs.reduce(f, init);
}

// `fold_while` is `fold` that can stop. Before each element is consumed,
// `done(acc)` is asked whether the answer is already known; when it is, the
// accumulator is returned and the rest of the array is never visited, so
// `done(init)` being true returns `init` with nothing consumed. This is the
// shape of alpha-beta pruning (`done = w => w.alpha >= w.beta`), of a budget
// that runs out, and of every search that knows when it is finished. Written
// over `fold`, each of those evaluates the whole array and looks correct doing
// it, which for a search is the difference between pruning and not pruning.
//
// There is no `Step<A>` continue-or-stop type here on purpose. A generic
// stdlib union would be the first of its kind, and a `match` over one gets no
// exhaustiveness check today, so the stop signal is a separate predicate the
// checker can already type.
export function fold_while<T, A>(
  xs: ReadonlyArray<T>,
  init: A,
  f: (acc: A, x: T) => A,
  done: (acc: A) => boolean,
): A {
  let acc = init;
  for (const x of xs) {
    if (done(acc)) {
      return acc;
    }
    acc = f(acc, x);
  }
  return acc;
}

// `try_fold` is `fold` whose step can fail. The first `Err` the callback
// returns is the result, and the elements after it are never visited; a run
// with no `Err` is `Ok` of the final accumulator. The error-carrying stop:
// parsing a list where one bad line fails the whole thing, or applying a
// sequence of operations where the first refusal stops the rest.
export function try_fold<T, A, E>(
  xs: ReadonlyArray<T>,
  init: A,
  f: (acc: A, x: T) => Result<A, E>,
): Result<A, E> {
  let acc = init;
  for (const x of xs) {
    const step = f(acc, x);
    if (step.tag === "Err") {
      return step;
    }
    acc = step.value;
  }
  return Ok(acc);
}

// The five reductions. `max`, `min`, `max_by` and `min_by` return an `Option`
// because an empty array has no maximum: handing back 0, or -Infinity, is a
// stand-in for an answer that does not exist, and a caller who forgets to check
// gets a wrong number instead of a diagnostic. `sum` returns a bare number
// because the sum of no numbers is 0, which is a real answer rather than a
// stand-in.
//
// `max_by` and `min_by` return the *first* element that achieves the extreme, so
// ties are broken by input order and a caller can rely on that.

export function max(xs: ReadonlyArray<number>): Option<number> {
  if (xs.length === 0) {
    return None;
  }
  let best = xs[0] as number;
  for (let i = 1; i < xs.length; i++) {
    const x = xs[i] as number;
    if (x > best) {
      best = x;
    }
  }
  return Some(best);
}

export function min(xs: ReadonlyArray<number>): Option<number> {
  if (xs.length === 0) {
    return None;
  }
  let best = xs[0] as number;
  for (let i = 1; i < xs.length; i++) {
    const x = xs[i] as number;
    if (x < best) {
      best = x;
    }
  }
  return Some(best);
}

export function sum(xs: ReadonlyArray<number>): number {
  let total = 0;
  for (const x of xs) {
    total += x;
  }
  return total;
}

// `key` is called once per element, left to right.
export function max_by<T>(xs: ReadonlyArray<T>, key: (x: T) => number): Option<T> {
  if (xs.length === 0) {
    return None;
  }
  let best = xs[0] as T;
  let bestKey = key(best);
  for (let i = 1; i < xs.length; i++) {
    const x = xs[i] as T;
    const k = key(x);
    // Strictly greater, so an equal key leaves the earlier element in place.
    if (k > bestKey) {
      best = x;
      bestKey = k;
    }
  }
  return Some(best);
}

export function min_by<T>(xs: ReadonlyArray<T>, key: (x: T) => number): Option<T> {
  if (xs.length === 0) {
    return None;
  }
  let best = xs[0] as T;
  let bestKey = key(best);
  for (let i = 1; i < xs.length; i++) {
    const x = xs[i] as T;
    const k = key(x);
    // Strictly less, so an equal key leaves the earlier element in place.
    if (k < bestKey) {
      best = x;
      bestKey = k;
    }
  }
  return Some(best);
}

// `index_of` uses primitive value equality (`===`), like `contains`; for
// records, prefer `find`/`any` with an explicit comparison. It returns the
// prelude `Option` rather than TS's `-1` sentinel.
export function index_of<T>(xs: ReadonlyArray<T>, value: T): Option<number> {
  const i = xs.indexOf(value);
  return i < 0 ? None : Some(i);
}

// `flat_map` flattens exactly one level, like TS `flatMap`.
export function flat_map<T, U>(xs: ReadonlyArray<T>, f: (x: T) => Array<U>): Array<U> {
  return xs.flatMap(f);
}

// `range`/`range_from` are the counted loops `for` has no other source for:
// `for i in range(n)` walks `0..n-1`. `range` clamps like `string.repeat` does,
// so a negative or fractional `count` becomes `Math.max(0, Math.trunc(count))`
// and `range(-1)` is `[]` rather than a throw.
export function range(count: number): Array<number> {
  const n = Math.max(0, Math.trunc(count));
  const out: Array<number> = [];
  for (let i = 0; i < n; i++) {
    out.push(i);
  }
  return out;
}

// `range_from(start, end)` walks `start..end-1`. The second argument is an
// exclusive end bound, the same reading `array.slice` and `string.slice` give a
// second numeric argument, so `range_from(2, 5)` is `[2, 3, 4]`. An end at or
// below `start` gives `[]`.
export function range_from(start: number, end: number): Array<number> {
  const lo = Math.trunc(start);
  const hi = Math.trunc(end);
  const out: Array<number> = [];
  for (let i = lo; i < hi; i++) {
    out.push(i);
  }
  return out;
}
