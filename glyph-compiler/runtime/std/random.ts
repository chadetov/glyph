// std/random — a seeded, reproducible pseudo-random generator.
//
// Native kernel: this module stays TypeScript on purpose. mulberry32 is the
// equivalent of a libc numeric primitive, and the runtime prelude is hand-written
// TS by design. Glyph itself can now express the core (the shift operators `>>>`
// and `<<` it needs are supported, D36), so this is a native-core choice, not a
// dogfooding gap.
//
// `seeded(n)` returns an `Rng` whose sequence is fully determined by the seed,
// so a test or simulation replays identically. It is a small, fast PRNG
// (mulberry32), suitable for generation and sampling, *not* for cryptography,
// use `std/crypto` for security-sensitive randomness.

import { type Option, Some, None } from "./option";

export type Rng = {
  // The next float in [0, 1).
  next: () => number;
  // A whole number drawn uniformly from the whole numbers in the real
  // interval [lo, hi): from ceil(lo) to ceil(hi) - 1.
  int: (lo: number, hi: number) => number;
  // A boolean, true with the given probability (default 0.5).
  bool: (probability?: number) => boolean;
  // A uniformly chosen element, or None for an empty array.
  pick: <T>(items: ReadonlyArray<T>) => Option<T>;
};

export function seeded(seed: number): Rng {
  let state = seed >>> 0;
  const nextFloat = (): number => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return {
    next: nextFloat,
    // A fractional bound is read exactly (G942): the whole numbers in [0.5, 3)
    // are 1 and 2. Whole bounds draw the same sequence as before. A range
    // holding no whole number is the caller's bug, as an index out of range
    // is, so it throws (G943): [3, 3), [5, 1) and [0.2, 0.8).
    int: (lo: number, hi: number) => {
      const from = Math.ceil(lo);
      const to = Math.ceil(hi);
      if (!(from < to)) {
        throw new RangeError(`rng.int: no whole number in [${String(lo)}, ${String(hi)})`);
      }
      return from + Math.floor(nextFloat() * (to - from));
    },
    bool: (probability: number = 0.5) => nextFloat() < probability,
    // Whether the array is empty depends on the data, so an empty one is an
    // absence, as `array.get` answers one (G944).
    pick: <T>(items: ReadonlyArray<T>): Option<T> =>
      items.length === 0 ? None : Some(items[Math.floor(nextFloat() * items.length)] as T),
  };
}
