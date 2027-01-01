// The standard functions that throw a RangeError on an argument the caller
// should have checked (G956, record 436 section 6). Each throw is documented
// in docs/reference/stdlib.md beside its function.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as crypto from "../../../glyph-compiler/runtime/std/crypto";
import * as intl from "../../../glyph-compiler/runtime/std/intl";
import * as time from "../../../glyph-compiler/runtime/std/time";

test("random_hex and random_bytes refuse a negative or fractional count alike", () => {
  for (const count of [-1, 1.5, Number.NaN]) {
    assert.throws(() => crypto.random_hex(count), {
      name: "RangeError",
      message: `crypto.random_hex: the count must be a whole number of at least 0, got ${String(count)}`,
    });
    assert.throws(() => crypto.random_bytes(count), {
      name: "RangeError",
      message: `crypto.random_bytes: the count must be a whole number of at least 0, got ${String(count)}`,
    });
  }
  assert.equal(crypto.random_hex(0), "");
  assert.equal(crypto.random_bytes(3).length, 3);
});

test("an intl formatter throws a RangeError for a malformed tag, and best_locale skips one", () => {
  assert.throws(() => intl.format_number("en_US", 1), { name: "RangeError" });
  assert.throws(() => intl.format_date("en_US", 0), { name: "RangeError" });
  assert.equal(intl.best_locale(["en_US", "en"]), "en");
});

test("format_fixed takes 0 to 100 digits and throws outside them", () => {
  assert.equal(intl.format_fixed("en", 1, 0), "1");
  assert.equal(intl.format_fixed("en", 1, 100).length, 102);
  assert.throws(() => intl.format_fixed("en", 1, -1), { name: "RangeError" });
  assert.throws(() => intl.format_fixed("en", 1, 101), { name: "RangeError" });
});

test("format_iso answers inside the Date range and throws outside it", () => {
  assert.equal(time.format_iso(8.64e15), "+275760-09-13T00:00:00.000Z");
  assert.equal(time.format_iso(-8.64e15), "-271821-04-20T00:00:00.000Z");
  assert.throws(() => time.format_iso(8.64e15 + 1), { name: "RangeError" });
  assert.throws(() => time.format_iso(Number.NaN), { name: "RangeError" });
});
