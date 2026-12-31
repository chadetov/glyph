// Shared helpers for the TypeScript-level stdlib tests. They run under
// `tsx --test`, import the runtime straight from `glyph-compiler/runtime/std/`,
// and are used only where a Glyph `@example` cannot reach the behaviour:
// sockets, servers, timers driven by a fake clock, and host failures.

import { test } from "node:test";
import * as http_node from "node:http";
import * as net_node from "node:net";

/**
 * A test of a documented behaviour that does not hold today.
 *
 * It passes while `fn` fails and fails once `fn` passes, so a fix has to
 * remove the entry from the suite's known-failure list together with this
 * marker. `scripts/check_stdlib_runtime.py` and
 * `scripts/check_stdlib_security.py` read every `known("slug", ...)` call and
 * hold it to the list.
 */
export function known(slug: string, name: string, fn: () => unknown | Promise<unknown>): void {
  test(`${name} [known failure: ${slug}]`, async () => {
    let failed = false;
    try {
      await fn();
    } catch {
      failed = true;
    }
    if (!failed) {
      throw new Error(
        `known failure ${slug} passes now: delete it from the known-failure list and turn the test into a plain one`,
      );
    }
  });
}

/** Resolve after `ms` of real time. */
export function delay(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

/** Wait for `cond` to hold, polling every 5 ms, or throw after `ms`. */
export async function until(cond: () => boolean, ms = 2000, what = "condition"): Promise<void> {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await delay(5);
  }
}

/**
 * A fake clock that replaces the global timer functions and clamps a delay
 * the way node does: anything above 2^31-1 ms, below 1 or not a number
 * becomes 1 ms. A runtime that hands node a 30-day delay therefore fires
 * after 1 ms here too, which is the #421 bug this clock exists to catch.
 */
export function fake_clock(): {
  now: () => number;
  tick: (ms: number) => void;
  pending: () => number;
  restore: () => void;
} {
  type Entry = { id: number; at: number; fn: () => void; every: number | null };
  const saved = {
    setTimeout: globalThis.setTimeout,
    clearTimeout: globalThis.clearTimeout,
    setInterval: globalThis.setInterval,
    clearInterval: globalThis.clearInterval,
  };
  let now = 0;
  let next = 1;
  const entries = new Map<number, Entry>();
  const clamp = (ms: unknown): number => {
    const n = Number(ms);
    return !(n >= 1 && n <= 2_147_483_647) ? 1 : n;
  };
  const handle = (id: number) => ({
    id,
    unref() {
      return this;
    },
    ref() {
      return this;
    },
    [Symbol.toPrimitive]: () => id,
  });
  const g = globalThis as unknown as Record<string, unknown>;
  g.setTimeout = (fn: () => void, ms?: number) => {
    const id = next++;
    entries.set(id, { id, at: now + clamp(ms), fn, every: null });
    return handle(id);
  };
  g.setInterval = (fn: () => void, ms?: number) => {
    const id = next++;
    entries.set(id, { id, at: now + clamp(ms), fn, every: clamp(ms) });
    return handle(id);
  };
  const clear = (h: unknown) => {
    if (h && typeof h === "object" && "id" in h) entries.delete((h as { id: number }).id);
  };
  g.clearTimeout = clear;
  g.clearInterval = clear;
  return {
    now: () => now,
    pending: () => entries.size,
    tick(ms: number) {
      const end = now + ms;
      for (;;) {
        let first: Entry | null = null;
        for (const e of entries.values()) {
          if (e.at <= end && (first === null || e.at < first.at)) first = e;
        }
        if (first === null) break;
        now = first.at;
        if (first.every === null) entries.delete(first.id);
        else first.at = now + first.every;
        first.fn();
      }
      now = end;
    },
    restore() {
      Object.assign(globalThis, saved);
    },
  };
}

/** A plain node HTTP server on 127.0.0.1 and a free port, for client tests. */
export async function node_server(
  handler: http_node.RequestListener,
): Promise<{ url: string; close: () => Promise<void> }> {
  const server = http_node.createServer(handler);
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", () => r()));
  const port = (server.address() as net_node.AddressInfo).port;
  return {
    url: `http://127.0.0.1:${port}`,
    close: () =>
      new Promise<void>((r) => {
        server.closeAllConnections();
        server.close(() => r());
      }),
  };
}

/**
 * Send raw bytes to `port` and collect what comes back until the peer closes
 * or `ms` passes. Returns the text and whether the peer closed.
 */
export function raw_exchange(
  port: number,
  payload: string | Uint8Array,
  ms = 2000,
): Promise<{ text: string; closed: boolean }> {
  return new Promise((resolve) => {
    const sock = net_node.connect(port, "127.0.0.1");
    const chunks: Buffer[] = [];
    let done = false;
    const finish = (closed: boolean) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      sock.destroy();
      resolve({ text: Buffer.concat(chunks).toString("latin1"), closed });
    };
    const timer = setTimeout(() => finish(false), ms);
    sock.on("data", (c) => chunks.push(c));
    sock.on("close", () => finish(true));
    sock.on("error", () => finish(true));
    sock.on("connect", () => sock.write(payload));
  });
}
