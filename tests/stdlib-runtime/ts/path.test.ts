// std/path's `within` in a fresh temporary directory (G949). Docs:
// docs/reference/stdlib.md#stdpath. TypeScript rather than Glyph because each
// case needs its own tree with planted links.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as path from "../../../glyph-compiler/runtime/std/path";
import * as node_fs from "node:fs";
import * as os from "node:os";
import * as p from "node:path";

function tree(): { top: string; root: string } {
  const top = node_fs.mkdtempSync(p.join(os.tmpdir(), "glyph-path-"));
  const root = p.join(top, "root");
  node_fs.mkdirSync(p.join(root, "sub"), { recursive: true });
  node_fs.writeFileSync(p.join(root, "sub", "a.txt"), "a");
  node_fs.writeFileSync(p.join(top, "outside.txt"), "x");
  return { top, root };
}

const kind = (r: ReturnType<typeof path.within>): string =>
  r.tag === "Ok" ? "Ok" : (r.value as path.PathError).kind.tag;
const value = (r: ReturnType<typeof path.within>): string => (r.tag === "Ok" ? (r.value as string) : `Err ${kind(r)}`);

test("within answers the joined, normalized path under the root", () => {
  const { root } = tree();
  assert.equal(value(path.within(root, "sub/./a.txt")), p.join(root, "sub", "a.txt"));
  assert.equal(value(path.within(root, "sub/../new.txt")), p.join(root, "new.txt"));
});

test("within refuses an absolute name and a .. that leaves the root, naming the name", () => {
  const { root } = tree();
  const abs = path.within(root, "/etc/passwd");
  assert.equal(kind(abs), "Absolute");
  assert.match((abs as { value: path.PathError }).value.message, /`\/etc\/passwd` is an absolute path/);
  const up = path.within(root, "sub/../../outside.txt");
  assert.equal(kind(up), "Escapes");
  assert.match((up as { value: path.PathError }).value.message, /leaves the root/);
});

test("within refuses a link that resolves outside the root, and keeps one that stays inside", () => {
  const { top, root } = tree();
  node_fs.symlinkSync(p.join(top, "outside.txt"), p.join(root, "out"));
  node_fs.symlinkSync(top, p.join(root, "updir"));
  node_fs.symlinkSync(p.join(top, "missing"), p.join(root, "dangling"));
  node_fs.symlinkSync("sub", p.join(root, "alias"));
  assert.equal(kind(path.within(root, "out")), "LinkOutside");
  assert.equal(kind(path.within(root, "updir/outside.txt")), "LinkOutside");
  assert.equal(kind(path.within(root, "updir/new.txt")), "LinkOutside");
  assert.equal(kind(path.within(root, "dangling")), "LinkOutside");
  assert.equal(value(path.within(root, "alias/a.txt")), p.join(root, "alias", "a.txt"));
});

test("within reads the root through its own link", () => {
  const { top, root } = tree();
  const via = p.join(top, "via");
  node_fs.symlinkSync(root, via);
  assert.equal(value(path.within(via, "sub/a.txt")), p.join(via, "sub", "a.txt"));
});

test("a failure while resolving is Other with the errno", () => {
  const { root } = tree();
  const loop = p.join(root, "loop");
  node_fs.symlinkSync(loop, loop);
  const r = path.within(root, "loop");
  assert.equal(kind(r), "Other");
  assert.equal(((r as { value: path.PathError }).value.kind as { code: string }).code, "ELOOP");
});

test("PathErrorKind holds the three payload-free kinds", () => {
  assert.deepEqual(path.PathErrorKind, {
    Absolute: { tag: "Absolute" },
    Escapes: { tag: "Escapes" },
    LinkOutside: { tag: "LinkOutside" },
  });
});
