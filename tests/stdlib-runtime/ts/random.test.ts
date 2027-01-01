// std/random's run-time refusals. Docs: docs/reference/stdlib.md#stdrandom.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as random from "../../../glyph-compiler/runtime/std/random";

// A range that holds no whole number throws a RangeError naming the bounds
// (G943), where it answered a value outside the range.
test("rng.int on an empty or inverted range throws a RangeError naming the bounds", () => {
  const rng = random.seeded(1);
  assert.throws(() => rng.int(3, 3), { name: "RangeError", message: "rng.int: no whole number in [3, 3)" });
  assert.throws(() => rng.int(5, 1), { name: "RangeError", message: "rng.int: no whole number in [5, 1)" });
  assert.throws(() => rng.int(0.2, 0.8), { name: "RangeError", message: "rng.int: no whole number in [0.2, 0.8)" });
  assert.throws(() => rng.int(Number.NaN, 3), { name: "RangeError" });
});

test("rng.int on a range of one whole number answers it", () => {
  const rng = random.seeded(1);
  assert.equal(rng.int(3, 4), 3);
  assert.equal(rng.int(2.5, 3.5), 3);
});
