// Security checklist for std/fs and std/path: path traversal and symlinks.
// The bar and the list: ./README.md.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "../../glyph-compiler/runtime/std/fs";
import * as path from "../../glyph-compiler/runtime/std/path";
import * as node_fs from "node:fs";
import * as os from "node:os";
import * as p from "node:path";

function sandbox(): { root: string; secret: string } {
  const top = node_fs.mkdtempSync(p.join(os.tmpdir(), "glyph-sec-fs-"));
  const root = p.join(top, "public");
  node_fs.mkdirSync(root);
  node_fs.writeFileSync(p.join(root, "ok.txt"), "public");
  const secret = p.join(top, "secret.txt");
  node_fs.writeFileSync(secret, "secret");
  return { root, secret };
}

test("traversal: a NUL byte in a path is an Err from every call, never a throw or a truncated path", () => {
  const { root } = sandbox();
  const bad = p.join(root, "ok.txt\u0000.png");
  for (const r of [
    fs.read_text(bad),
    fs.read_bytes(bad),
    fs.write_text(bad, "x"),
    fs.write_bytes(bad, new Uint8Array()),
    fs.append_text(bad, "x"),
    fs.append_bytes(bad, new Uint8Array()),
    fs.make_dir(bad),
    fs.remove(bad),
    fs.read_dir(bad),
    fs.stat(bad),
    fs.open_lines(bad),
  ]) {
    assert.equal(r.tag, "Err");
  }
  assert.equal(fs.exists(bad), false);
  assert.equal(fs.is_dir(bad), false);
  assert.equal(node_fs.readFileSync(p.join(root, "ok.txt"), "utf8"), "public");
});

test("traversal: path.relative shows when a joined name has left its root", () => {
  const { root } = sandbox();
  const inside = path.join([root, "sub/../ok.txt"]);
  const outside = path.join([root, "../secret.txt"]);
  assert.equal(path.relative(root, inside), "ok.txt");
  assert.ok(path.relative(root, outside).startsWith(".."));
  assert.equal(path.is_absolute(path.join([root, "/etc/passwd"])), true);
  assert.equal(path.join([root, "/etc/passwd"]).startsWith(root), true);
});

// `path.within` keeps a name from a client under a root (G949): it refuses an
// absolute name, a `..` that leaves the root, and a link that resolves outside
// it, and answers the joined path otherwise. `path.join` stays as node's.
test("traversal: an untrusted name joined under a root cannot read outside it", () => {
  const { root } = sandbox();
  for (const name of ["../secret.txt", "sub/../../secret.txt", "./../secret.txt"]) {
    const r = path.within(root, name);
    assert.equal(r.tag, "Err", name);
    assert.deepEqual((r as { value: path.PathError }).value.kind, { tag: "Escapes" }, name);
  }
  const abs = path.within(root, "/etc/passwd");
  assert.deepEqual((abs as { value: path.PathError }).value.kind, { tag: "Absolute" });
  const ok = path.within(root, "sub/../ok.txt");
  assert.equal(ok.tag, "Ok");
  const read = fs.read_text((ok as { value: string }).value);
  assert.equal(read.tag === "Ok" ? (read as { value: string }).value : "", "public");
  const nul = path.within(root, "ok.txt\u0000.png");
  assert.equal(nul.tag, "Err");
});

test("symlinks: path.within refuses a link, live or dangling, that resolves outside the root", () => {
  const { root, secret } = sandbox();
  node_fs.symlinkSync(secret, p.join(root, "link"));
  node_fs.symlinkSync(p.join(p.dirname(root), "nowhere"), p.join(root, "dangling"));
  node_fs.symlinkSync(p.dirname(root), p.join(root, "up"));
  node_fs.symlinkSync("ok.txt", p.join(root, "inner"));
  for (const name of ["link", "dangling", "up/secret.txt", "up/new.txt"]) {
    const r = path.within(root, name);
    assert.equal(r.tag, "Err", name);
    assert.deepEqual((r as { value: path.PathError }).value.kind, { tag: "LinkOutside" }, name);
  }
  assert.equal(path.within(root, "inner").tag, "Ok");
  assert.equal(path.within(root, "new/dir/file.txt").tag, "Ok");
});

test("symlinks: remove takes the link away and leaves its target", () => {
  const { root, secret } = sandbox();
  const link = p.join(root, "link");
  node_fs.symlinkSync(secret, link);
  assert.equal(fs.remove(link).tag, "Ok");
  assert.equal(node_fs.readFileSync(secret, "utf8"), "secret");
});

test("symlinks: a link cycle is an Err (ELOOP), not a hang", () => {
  const { root } = sandbox();
  const a = p.join(root, "a");
  const b = p.join(root, "b");
  node_fs.symlinkSync(b, a);
  node_fs.symlinkSync(a, b);
  for (const r of [fs.read_text(a), fs.stat(a), fs.read_dir(a), fs.open_lines(a)]) {
    assert.equal(r.tag, "Err");
  }
  assert.equal(fs.is_dir(a), false);
  const dir_loop = p.join(root, "d");
  node_fs.mkdirSync(dir_loop);
  node_fs.symlinkSync("..", p.join(dir_loop, "up"));
  const names = fs.read_dir(dir_loop);
  assert.equal(names.tag, "Ok");
  assert.deepEqual((names as { value: string[] }).value, ["up"]);
});

test("symlinks: stat and is_dir follow a link, as documented, so a link to a directory reports the directory", () => {
  const { root } = sandbox();
  const link = p.join(root, "up");
  node_fs.symlinkSync(p.dirname(root), link);
  assert.equal(fs.is_dir(link), true);
  const info = fs.stat(link);
  assert.equal(info.tag, "Ok");
  assert.equal((info as { value: fs.FileInfo }).value.is_dir, true);
});

// A program that writes a file in a directory another user can write to (a
// shared temp dir, an upload folder) would follow a symlink planted at that
// name and overwrite the link's target. Record 436 rules the default stays
// (a configuration file reached through a link is legitimate), and every write
// takes `{ create: "exclusive", follow_links: false }` to refuse it (G950).
test("symlinks: a write told not to follow links, or to create only, leaves a planted link's target alone", () => {
  const { root, secret } = sandbox();
  const planted = p.join(root, "report.txt");
  node_fs.symlinkSync(secret, planted);
  const kinds: string[] = [];
  for (const r of [
    fs.write_text(planted, "overwritten", { follow_links: false }),
    fs.write_bytes(planted, new Uint8Array([1]), { follow_links: false }),
    fs.append_text(planted, "more", { follow_links: false }),
    fs.append_bytes(planted, new Uint8Array([1]), { follow_links: false }),
    fs.write_text(planted, "overwritten", { create: "exclusive" }),
    fs.append_text(planted, "more", { create: "exclusive" }),
  ]) {
    assert.equal(r.tag, "Err");
    const k = (r as { value: fs.FsError }).value.kind;
    kinds.push(k.tag === "Other" ? `Other:${k.code}` : k.tag);
  }
  assert.deepEqual(kinds, ["Other:ELOOP", "Other:ELOOP", "Other:ELOOP", "Other:ELOOP", "AlreadyExists", "AlreadyExists"]);
  assert.equal(node_fs.readFileSync(secret, "utf8"), "secret");
  assert.equal(fs.write_text(planted, "followed").tag, "Ok", "the default follows the link, as documented");
  assert.equal(node_fs.readFileSync(secret, "utf8"), "followed");
});
