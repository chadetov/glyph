// std/timers, and the long waits of std/time, against a fake clock that clamps
// like node. Docs: docs/reference/stdlib.md#stdtimers.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as timers from "../../../glyph-compiler/runtime/std/timers";
import * as time from "../../../glyph-compiler/runtime/std/time";
import { fake_clock } from "./harness";

const DAY = 24 * 60 * 60 * 1000;
const HOST_MAX = 2_147_483_647;

test("after fires once, at its delay and not before", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    timers.after(100, () => n++);
    clock.tick(99);
    assert.equal(n, 0);
    clock.tick(1);
    assert.equal(n, 1);
    clock.tick(1000);
    assert.equal(n, 1);
  } finally {
    clock.restore();
  }
});

test("every waits one interval before its first run and repeats until cancelled", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    const t = timers.every(10, () => n++);
    clock.tick(9);
    assert.equal(n, 0);
    clock.tick(31);
    assert.equal(n, 4);
    timers.cancel(t);
    clock.tick(100);
    assert.equal(n, 4);
  } finally {
    clock.restore();
  }
});

test("cancel stops a pending after, and repeating it or cancelling a fired timer does nothing", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    const t = timers.after(10, () => n++);
    timers.cancel(t);
    timers.cancel(t);
    clock.tick(20);
    assert.equal(n, 0);
    const fired = timers.after(1, () => n++);
    clock.tick(5);
    assert.equal(n, 1);
    timers.cancel(fired);
    timers.cancel(fired);
  } finally {
    clock.restore();
  }
});

test("unref returns the same timer", () => {
  const t = timers.after(5, () => {});
  assert.equal(timers.unref(t), t);
  timers.cancel(t);
});

test("an unref'd timer does not hold the process open", async () => {
  const { spawnSync } = await import("node:child_process");
  const here = new URL("../../../glyph-compiler/runtime/std/timers.ts", import.meta.url).pathname;
  const script = `import * as t from ${JSON.stringify(here)}; t.unref(t.after(60000, () => {})); t.unref(t.every(60000, () => {})); t.unref(t.after(${HOST_MAX} * 2, () => {}));`;
  const started = Date.now();
  const r = spawnSync("tsx", ["--eval", script], { encoding: "utf8", timeout: 20000 });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(Date.now() - started < 15000, "the process waited on an unref'd timer");
});

test("sleep resolves after its delay", async () => {
  const started = Date.now();
  await timers.sleep(30);
  assert.ok(Date.now() - started >= 25);
});

test("a 30-day after does not fire early (#421) and fires at 30 days", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    timers.after(30 * DAY, () => n++);
    clock.tick(1);
    assert.equal(n, 0, "fired after 1 ms: the delay was clamped");
    clock.tick(HOST_MAX);
    assert.equal(n, 0, "fired at the host's 24.8-day limit");
    clock.tick(30 * DAY - HOST_MAX - 2);
    assert.equal(n, 0);
    clock.tick(1);
    assert.equal(n, 1);
    clock.tick(60 * DAY);
    assert.equal(n, 1);
  } finally {
    clock.restore();
  }
});

test("a 30-day every repeats at 30-day intervals, and cancel stops it between parts", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    const t = timers.every(30 * DAY, () => n++);
    clock.tick(30 * DAY - 1);
    assert.equal(n, 0);
    clock.tick(1);
    assert.equal(n, 1);
    clock.tick(30 * DAY);
    assert.equal(n, 2);
    clock.tick(HOST_MAX);
    timers.cancel(t);
    clock.tick(100 * DAY);
    assert.equal(n, 2);
    assert.equal(clock.pending(), 0);
  } finally {
    clock.restore();
  }
});

test("a delay exactly at the host limit fires at that delay", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    timers.after(HOST_MAX, () => n++);
    clock.tick(HOST_MAX - 1);
    assert.equal(n, 0);
    clock.tick(1);
    assert.equal(n, 1);
  } finally {
    clock.restore();
  }
});

test("time.sleep over the host limit does not resolve early", async () => {
  const clock = fake_clock();
  try {
    let done = false;
    void time.sleep(time.Duration.ms(30 * DAY)).then(() => (done = true));
    clock.tick(HOST_MAX + 1);
    await Promise.resolve();
    assert.equal(done, false);
    clock.tick(30 * DAY);
    await new Promise((r) => setImmediate(r));
    assert.equal(done, true);
  } finally {
    clock.restore();
  }
});

test("time.debounce over the host limit waits the full time, with the latest arguments", () => {
  const clock = fake_clock();
  try {
    const seen: number[] = [];
    const d = time.debounce(time.Duration.ms(30 * DAY), (x: number) => seen.push(x));
    d(1);
    d(2);
    clock.tick(HOST_MAX + 1);
    assert.deepEqual(seen, []);
    clock.tick(30 * DAY);
    assert.deepEqual(seen, [2]);
  } finally {
    clock.restore();
  }
});

// A delay of Infinity never fires (G937). The timer is pending like any other:
// it holds the process, and cancel and unref still work.
test("after(Infinity) does not fire, stays pending, and cancels", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    const t = timers.after(Infinity, () => n++);
    clock.tick(30 * DAY);
    clock.tick(4 * HOST_MAX);
    assert.equal(n, 0);
    assert.equal(clock.pending(), 1);
    assert.equal(timers.unref(t), t);
    timers.cancel(t);
    assert.equal(clock.pending(), 0);
    clock.tick(30 * DAY);
    assert.equal(n, 0);
  } finally {
    clock.restore();
  }
});

test("every(Infinity) does not fire and cancels", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    const t = timers.every(Infinity, () => n++);
    clock.tick(4 * HOST_MAX);
    assert.equal(n, 0);
    timers.cancel(t);
    assert.equal(clock.pending(), 0);
  } finally {
    clock.restore();
  }
});

test("sleep(Infinity) does not resolve", async () => {
  const clock = fake_clock();
  try {
    let done = false;
    void timers.sleep(Infinity).then(() => {
      done = true;
    });
    clock.tick(4 * HOST_MAX);
    await new Promise((r) => setImmediate(r));
    assert.equal(done, false);
  } finally {
    clock.restore();
  }
});

// NaN and negative delays run on the next turn, as a delay of 0.
test("after(NaN) and after of a negative delay run on the next turn", () => {
  const clock = fake_clock();
  try {
    let n = 0;
    timers.after(NaN, () => n++);
    timers.after(-5, () => n++);
    timers.after(-Infinity, () => n++);
    assert.equal(n, 0);
    clock.tick(1);
    assert.equal(n, 3);
  } finally {
    clock.restore();
  }
});

// The same on the real host clock, which clamps a delay it cannot hold to 1 ms.
test("after(Infinity) has not fired after a bounded real wait", async () => {
  let n = 0;
  const t = timers.after(Infinity, () => n++);
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(n, 0);
  timers.cancel(t);
});
