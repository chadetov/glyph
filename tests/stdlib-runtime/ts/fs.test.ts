// std/fs in a fresh temporary directory. Docs: docs/reference/stdlib.md#stdfs.
// TypeScript rather than Glyph because each case needs its own temporary
// directory, a planted file mode or a symlink.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "../../../glyph-compiler/runtime/std/fs";
import * as node_fs from "node:fs";
import * as os from "node:os";
import * as p from "node:path";

function tmp(): string {
  return node_fs.mkdtempSync(p.join(os.tmpdir(), "glyph-std-fs-"));
}
const v = <T>(r: { tag: string }): T => {
  assert.equal(r.tag, "Ok", JSON.stringify(r));
  return (r as unknown as { value: T }).value;
};
const kind = (r: { tag: string }): string => {
  assert.equal(r.tag, "Err", JSON.stringify(r));
  const e = (r as unknown as { value: fs.FsError }).value;
  assert.ok(e.message.length > 0);
  return e.kind.tag === "Other" ? `Other:${(e.kind as { code: string }).code}` : e.kind.tag;
};

test("write_text, read_text and append_text round-trip UTF-8 and create the file", () => {
  const d = tmp();
  const f = p.join(d, "a.txt");
  v(fs.write_text(f, "hé"));
  assert.equal(v<string>(fs.read_text(f)), "hé");
  v(fs.append_text(f, "!"));
  v(fs.append_text(p.join(d, "new.log"), "line\n"));
  assert.equal(v<string>(fs.read_text(f)), "hé!");
  assert.equal(v<string>(fs.read_text(p.join(d, "new.log"))), "line\n");
});

test("read_text replaces invalid UTF-8 with U+FFFD and reports success; read_bytes keeps the octets", () => {
  const d = tmp();
  const f = p.join(d, "b.bin");
  v(fs.write_bytes(f, new Uint8Array([0x89, 0x50, 0xff])));
  assert.equal(v<string>(fs.read_text(f)), "�P�");
  assert.deepEqual([...v<Uint8Array>(fs.read_bytes(f))], [0x89, 0x50, 0xff]);
  v(fs.append_bytes(f, new Uint8Array([1])));
  assert.deepEqual([...v<Uint8Array>(fs.read_bytes(f))], [0x89, 0x50, 0xff, 1]);
});

test("each errno arrives as its named kind", () => {
  const d = tmp();
  const f = p.join(d, "file");
  node_fs.writeFileSync(f, "x");
  assert.equal(kind(fs.read_text(p.join(d, "missing"))), "NotFound");
  assert.equal(kind(fs.read_text(d)), "IsADirectory");
  assert.equal(kind(fs.read_text(p.join(f, "below"))), "NotADirectory");
  assert.equal(kind(fs.read_dir(f)), "NotADirectory");
  assert.equal(kind(fs.read_bytes(p.join(d, "missing"))), "NotFound");
  assert.equal(kind(fs.write_text(p.join(d, "no", "dir", "x"), "")), "NotFound");
  assert.equal(kind(fs.write_bytes(d, new Uint8Array())), "IsADirectory");
  assert.equal(kind(fs.append_text(d, "")), "IsADirectory");
  assert.equal(kind(fs.append_bytes(d, new Uint8Array())), "IsADirectory");
  assert.equal(kind(fs.make_dir(p.join(f, "sub"))), "NotADirectory");
  assert.equal(kind(fs.remove(p.join(d, "missing"))), "NotFound");
  assert.equal(kind(fs.stat(p.join(d, "missing"))), "NotFound");
  if (process.getuid && process.getuid() !== 0) {
    const locked = p.join(d, "locked");
    node_fs.writeFileSync(locked, "x");
    node_fs.chmodSync(locked, 0o000);
    assert.equal(kind(fs.read_text(locked)), "PermissionDenied");
    node_fs.chmodSync(locked, 0o600);
  }
  const loop = p.join(d, "loop");
  node_fs.symlinkSync(loop, loop);
  assert.equal(kind(fs.read_text(loop)), "Other:ELOOP");
});

test("ErrorKind holds the five payload-free kinds", () => {
  assert.deepEqual(fs.ErrorKind, {
    NotFound: { tag: "NotFound" },
    IsADirectory: { tag: "IsADirectory" },
    NotADirectory: { tag: "NotADirectory" },
    PermissionDenied: { tag: "PermissionDenied" },
    AlreadyExists: { tag: "AlreadyExists" },
  });
});

test("make_dir creates parents and is idempotent", () => {
  const d = tmp();
  const deep = p.join(d, "a", "b", "c");
  v(fs.make_dir(deep));
  v(fs.make_dir(deep));
  assert.equal(fs.is_dir(deep), true);
});

test("exists and is_dir answer without a Result; is_dir follows a link and is false for a missing path", () => {
  const d = tmp();
  const f = p.join(d, "f");
  node_fs.writeFileSync(f, "");
  node_fs.symlinkSync(d, p.join(d, "link"));
  assert.equal(fs.exists(f), true);
  assert.equal(fs.exists(p.join(d, "nope")), false);
  assert.equal(fs.is_dir(d), true);
  assert.equal(fs.is_dir(f), false);
  assert.equal(fs.is_dir(p.join(d, "nope")), false);
  assert.equal(fs.is_dir(p.join(d, "link")), true);
});

test("read_dir gives entry names only, without . and .., not recursive", () => {
  const d = tmp();
  node_fs.mkdirSync(p.join(d, "sub"));
  node_fs.writeFileSync(p.join(d, "sub", "deep"), "");
  node_fs.writeFileSync(p.join(d, "x"), "");
  assert.deepEqual(v<string[]>(fs.read_dir(d)).sort(), ["sub", "x"]);
  assert.deepEqual(v<string[]>(fs.read_dir(p.join(d, "sub"))), ["deep"]);
});

test("stat reports size, kind and an integer modified time, following symlinks", () => {
  const d = tmp();
  const f = p.join(d, "f");
  node_fs.writeFileSync(f, "12345");
  node_fs.symlinkSync(f, p.join(d, "link"));
  const info = v<fs.FileInfo>(fs.stat(p.join(d, "link")));
  assert.equal(info.size, 5);
  assert.equal(info.is_file, true);
  assert.equal(info.is_dir, false);
  assert.ok(Number.isInteger(info.modified));
  assert.ok(Math.abs(info.modified - Date.now()) < 60_000);
  assert.equal(v<fs.FileInfo>(fs.stat(d)).is_dir, true);
});

test("remove deletes a file, refuses a directory, and removes a symlink rather than its target", () => {
  const d = tmp();
  const f = p.join(d, "f");
  node_fs.writeFileSync(f, "keep");
  node_fs.symlinkSync(f, p.join(d, "link"));
  v(fs.remove(p.join(d, "link")));
  assert.equal(node_fs.readFileSync(f, "utf8"), "keep");
  v(fs.remove(f));
  assert.equal(fs.exists(f), false);
  node_fs.mkdirSync(p.join(d, "dir"));
  assert.equal(fs.remove(p.join(d, "dir")).tag, "Err");
  assert.equal(fs.is_dir(p.join(d, "dir")), true);
});

test("next_line yields lines without \\n or \\r\\n, a last line without a newline, then Ok(None) forever", () => {
  const d = tmp();
  const f = p.join(d, "lines");
  node_fs.writeFileSync(f, "a\r\nb\n\nc");
  const r = v<fs.LineReader>(fs.open_lines(f));
  const out: string[] = [];
  for (;;) {
    const o = v<{ tag: string; value?: string }>(fs.next_line(r));
    if (o.tag === "None") break;
    out.push(o.value as string);
  }
  assert.deepEqual(out, ["a", "b", "", "c"]);
  assert.equal(v<{ tag: string }>(fs.next_line(r)).tag, "None");
  fs.close_lines(r);
});

test("a line longer than a 64 KiB chunk and a character split across chunks arrive whole", () => {
  const d = tmp();
  const f = p.join(d, "long");
  const long = "x".repeat(65535) + "€" + "y".repeat(70000);
  node_fs.writeFileSync(f, `${long}\nend\n`);
  const r = v<fs.LineReader>(fs.open_lines(f));
  assert.equal(v<{ value: string }>(fs.next_line(r)).value, long);
  assert.equal(v<{ value: string }>(fs.next_line(r)).value, "end");
  assert.equal(v<{ tag: string }>(fs.next_line(r)).tag, "None");
});

test("an empty file is Ok(None) at once; close_lines twice is fine and a closed reader reports the end", () => {
  const d = tmp();
  const f = p.join(d, "empty");
  node_fs.writeFileSync(f, "");
  const r = v<fs.LineReader>(fs.open_lines(f));
  assert.equal(v<{ tag: string }>(fs.next_line(r)).tag, "None");
  node_fs.writeFileSync(f, "a\nb\n");
  const r2 = v<fs.LineReader>(fs.open_lines(f));
  assert.equal(v<{ value: string }>(fs.next_line(r2)).value, "a");
  fs.close_lines(r2);
  fs.close_lines(r2);
  assert.equal(v<{ tag: string }>(fs.next_line(r2)).tag, "None");
});

test("open_lines on a missing file is Err NotFound; on a directory it opens and the first next_line is IsADirectory", () => {
  const d = tmp();
  assert.equal(kind(fs.open_lines(p.join(d, "missing"))), "NotFound");
  const r = fs.open_lines(d);
  if (r.tag === "Ok") {
    assert.equal(kind(fs.next_line((r as { value: fs.LineReader }).value)), "IsADirectory");
  } else {
    assert.equal(kind(r), "IsADirectory");
  }
});

// G950: the options every write takes. Left out, a write creates or replaces
// the file and follows a link at the path.
test("a write with create: \"exclusive\" makes a new file and is AlreadyExists for one that is there", () => {
  const d = tmp();
  const f = p.join(d, "new.txt");
  v(fs.write_text(f, "one", { create: "exclusive" }));
  assert.equal(kind(fs.write_text(f, "two", { create: "exclusive" })), "AlreadyExists");
  assert.equal(kind(fs.append_text(f, "two", { create: "exclusive" })), "AlreadyExists");
  assert.equal(kind(fs.write_bytes(f, new Uint8Array([1]), { create: "exclusive" })), "AlreadyExists");
  assert.equal(node_fs.readFileSync(f, "utf8"), "one");
  v(fs.append_text(f, "+", { create: "always" }));
  v(fs.append_bytes(f, new Uint8Array([0x21]), {}));
  assert.equal(node_fs.readFileSync(f, "utf8"), "one+!");
  v(fs.write_bytes(f, new Uint8Array([0x61]), { create: "always", follow_links: false }));
  assert.equal(node_fs.readFileSync(f, "utf8"), "a");
});

test("a write with follow_links: false refuses a link at the path with ELOOP, and writes a plain file", () => {
  const d = tmp();
  const target = p.join(d, "target.txt");
  node_fs.writeFileSync(target, "kept");
  const link = p.join(d, "link");
  node_fs.symlinkSync(target, link);
  assert.equal(kind(fs.write_text(link, "x", { follow_links: false })), "Other:ELOOP");
  assert.equal(kind(fs.append_bytes(link, new Uint8Array([1]), { follow_links: false })), "Other:ELOOP");
  assert.equal(node_fs.readFileSync(target, "utf8"), "kept");
  v(fs.write_text(target, "plain", { follow_links: false }));
  assert.equal(node_fs.readFileSync(target, "utf8"), "plain");
});

test("a create value outside the two is an Err, not a throw", () => {
  const d = tmp();
  const r = fs.write_text(p.join(d, "f"), "x", { create: "sometimes" as "always" });
  assert.equal(kind(r), "Other:EINVAL");
  assert.equal(node_fs.existsSync(p.join(d, "f")), false);
});
