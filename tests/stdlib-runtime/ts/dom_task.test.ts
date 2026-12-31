// std/dom under node, where there is no document, and the failure paths of
// std/task that a Glyph example cannot observe (a rejected join, stderr).
// Docs: docs/reference/stdlib.md#stddom and #stdtask.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as dom from "../../../glyph-compiler/runtime/std/dom";
import * as task from "../../../glyph-compiler/runtime/std/task";

test("every dom call throws where there is no document; the module itself loads", () => {
  assert.throws(() => dom.title());
  assert.throws(() => dom.set_title("x"));
  assert.throws(() => dom.element_by_id("root"));
  assert.throws(() => dom.location());
});

test("dom reads the page when a document and location are present", () => {
  const g = globalThis as unknown as Record<string, unknown>;
  const el = { id: "root" };
  g.document = {
    title: "t",
    getElementById: (id: string) => (id === "root" ? el : null),
    location: { href: "https://example.com:8443/a/b?x=1#h" },
  };
  try {
    assert.equal(dom.title(), "t");
    dom.set_title("next");
    assert.equal(dom.title(), "next");
    assert.equal(dom.element_by_id("root").tag, "Some");
    assert.equal(dom.element_by_id("other").tag, "None");
    const u = dom.location() as unknown as { host: string };
    assert.equal(u.host, "example.com");
    (g.document as { location: unknown }).location = null;
    assert.throws(() => dom.location(), /no address/);
  } finally {
    delete g.document;
  }
});

test("all and pool are fail-fast: the first rejection rejects the join", async () => {
  const fail = () => Promise.reject(new Error("no"));
  await assert.rejects(task.all([() => 1, fail, () => 3]), /no/);
  await assert.rejects(task.pool(2, [() => 1, fail, () => 3]), /no/);
  await assert.rejects(task.race([fail, () => new Promise((r) => setTimeout(() => r(1), 50))]), /no/);
});

test("a plain fn that throws rejects its task, and the tasks after it still start (#420)", async () => {
  const started: number[] = [];
  const r = await task.all_settled<number>([
    () => (started.push(1), 1),
    () => {
      throw new Error("sync");
    },
    () => (started.push(3), 3),
  ]);
  assert.deepEqual(started, [1, 3]);
  assert.deepEqual(r.map((o) => o.ok), [true, false, true]);
  await assert.rejects(task.all([() => { throw new Error("sync"); }]), /sync/);
});

test("pool with a limit below 1 runs as limit 1, and pool_settled keeps every outcome", async () => {
  let running = 0;
  let peak = 0;
  const t = () => async () => {
    running++;
    peak = Math.max(peak, running);
    await new Promise((r) => setTimeout(r, 5));
    running--;
    return 1;
  };
  assert.deepEqual(await task.pool(-3, [t(), t(), t()]), [1, 1, 1]);
  assert.equal(peak, 1);
  const out = await task.pool_settled(2, [t(), () => Promise.reject(new Error("x")), t()]);
  assert.deepEqual(out.map((o) => o.ok), [true, false, true]);
});

test("a detached task's failure is printed on stderr, not lost and not an unhandled rejection", async () => {
  const lines: string[] = [];
  const original = console.error;
  console.error = (...args: unknown[]) => lines.push(args.map(String).join(" "));
  let unhandled = false;
  const onUnhandled = () => (unhandled = true);
  process.on("unhandledRejection", onUnhandled);
  try {
    task.detach(async () => {
      throw new Error("detached boom");
    });
    await new Promise((r) => setTimeout(r, 20));
  } finally {
    console.error = original;
    process.off("unhandledRejection", onUnhandled);
  }
  assert.equal(unhandled, false);
  assert.ok(lines.some((l) => l.includes("std/task: a detached task failed") && l.includes("detached boom")), lines.join("\n"));
});
