// Security checklist for the `glyph run` cache: symlinks and permissions
// (#425). Runs the compiler named by GLYPH_BIN in a private TMPDIR.
// The bar and the list: ./README.md.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as node_fs from "node:fs";
import * as os from "node:os";
import * as p from "node:path";
import { spawnSync } from "node:child_process";

const GLYPH = process.env.GLYPH_BIN ?? p.resolve(import.meta.dirname, "../../glyph-compiler/target/release/glyph");
const unix = process.platform !== "win32";

function project(): { dir: string; temp: string } {
  // Short paths: tsx puts a socket under TMPDIR, and a socket path is limited
  // to about 100 bytes.
  const top = node_fs.mkdtempSync(p.join(os.tmpdir(), "gsc-"));
  const dir = p.join(top, "app");
  node_fs.mkdirSync(dir);
  node_fs.writeFileSync(p.join(dir, "main.glyph"), 'module main\n\nimport std/io\n\npub fn main() -> number {\n  io.println("hi")\n  return 0\n}\n');
  const temp = p.join(top, "t");
  node_fs.mkdirSync(temp);
  return { dir, temp };
}

function run(dir: string, temp: string): string {
  const r = spawnSync(GLYPH, ["run", "--no-tsc", p.join(dir, "main.glyph")], {
    env: { ...process.env, TMPDIR: temp },
    encoding: "utf8",
    timeout: 120_000,
  });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout, "hi\n");
  return r.stdout;
}

function caches(temp: string): string[] {
  return node_fs.readdirSync(temp).filter((n) => n.startsWith("glyph-run-cache")).sort();
}

const uid = unix ? process.getuid!() : 0;

test("cache permissions: the run cache is the user's own: named by uid and closed to everyone else", { skip: !unix }, () => {
  const { dir, temp } = project();
  run(dir, temp);
  const names = caches(temp);
  assert.deepEqual(names, [`glyph-run-cache-${uid}`]);
  const st = node_fs.lstatSync(p.join(temp, names[0] as string));
  assert.equal(st.isDirectory(), true);
  assert.equal(st.mode & 0o777, 0o700);
});

test("cache permissions: a run cache left open to others is closed to 0700 before it is used", { skip: !unix }, () => {
  const { dir, temp } = project();
  const cache = p.join(temp, `glyph-run-cache-${uid}`);
  node_fs.mkdirSync(cache);
  node_fs.chmodSync(cache, 0o777);
  run(dir, temp);
  assert.equal(node_fs.lstatSync(cache).mode & 0o777, 0o700);
});

test("symlinks: nothing is written through a symlink planted at the cache's name (#425)", { skip: !unix }, () => {
  const { dir, temp } = project();
  const planted = p.join(temp, "planted");
  node_fs.mkdirSync(planted);
  node_fs.symlinkSync(planted, p.join(temp, `glyph-run-cache-${uid}`));
  run(dir, temp);
  assert.deepEqual(node_fs.readdirSync(planted), []);
  const own = caches(temp).filter((n) => n !== `glyph-run-cache-${uid}`);
  assert.equal(own.length, 1, caches(temp).join(", "));
  assert.equal(node_fs.lstatSync(p.join(temp, own[0] as string)).mode & 0o777, 0o700);
});

test("symlinks: a planted dangling symlink at the cache's name is not followed into creating its target", { skip: !unix }, () => {
  const { dir, temp } = project();
  const target = p.join(temp, "would-be-created");
  node_fs.symlinkSync(target, p.join(temp, `glyph-run-cache-${uid}`));
  run(dir, temp);
  assert.equal(node_fs.existsSync(target), false);
});
