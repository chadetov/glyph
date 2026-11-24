// The watch build prints one pretty-printed JSON object per build on stdout,
// and a pipe hands them over in arbitrary chunks.
import { test } from "node:test";
import assert from "node:assert/strict";
import { jsonStream } from "../index.js";

const reports = [
  { ok: true, errors: 0, emitted: ["app.ts"], diagnostics: [] },
  { ok: false, errors: 1, diagnostics: [{ file: "app.glyph", message: "expected `}` here, found \"{\" \\ {" }] },
];
const text = reports.map((r) => JSON.stringify(r, null, 2)).join("\n");

test("objects split across every possible chunk boundary", () => {
  for (let cut = 0; cut <= text.length; cut++) {
    const seen = [];
    const feed = jsonStream((o) => seen.push(o));
    feed(text.slice(0, cut));
    feed(text.slice(cut));
    assert.deepEqual(seen, reports, `cut at ${cut}`);
  }
});

test("one character at a time", () => {
  const seen = [];
  const feed = jsonStream((o) => seen.push(o));
  for (const c of text) feed(c);
  assert.deepEqual(seen, reports);
});

test("text between objects is ignored", () => {
  const seen = [];
  const feed = jsonStream((o) => seen.push(o));
  feed("glyph build: watching\n" + JSON.stringify(reports[0]) + "\n\n" + JSON.stringify(reports[1]));
  assert.deepEqual(seen, reports);
});
