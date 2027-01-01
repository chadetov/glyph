// std/decimal's run-time refusal. Docs: docs/reference/stdlib.md#stddecimal.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as decimal from "../../../glyph-compiler/runtime/std/decimal";

// Division by zero is a defined error with a precise message (G952).
test("d.div by zero throws a RangeError saying the divisor is 0", () => {
  const five = decimal.from_int(5, 2);
  assert.throws(() => five.div(decimal.zero, 2), {
    name: "RangeError",
    message: "division by zero: the divisor is 0",
  });
  assert.throws(() => five.div(decimal.from_int(0, 4), 0), { name: "RangeError" });
  assert.equal(five.div(decimal.from_int(2, 0), 2).to_string(), "0.03");
});
