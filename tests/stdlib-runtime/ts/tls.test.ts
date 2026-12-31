// std/tls against local peers that cannot finish a handshake. No certificate
// is needed: every documented failure path is reachable without one.
// Docs: docs/reference/stdlib.md#stdtls.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as tls from "../../../glyph-compiler/runtime/std/tls";
import * as net_node from "node:net";
import { known } from "./harness";

type R = Awaited<ReturnType<typeof tls.connect>>;
const message = (r: R): string => {
  assert.equal(r.tag, "Err");
  return (r as { value: string }).value;
};

async function peer(on: (s: net_node.Socket) => void): Promise<{ port: number; close: () => void }> {
  const sockets: net_node.Socket[] = [];
  const server = net_node.createServer((s) => {
    sockets.push(s);
    s.on("error", () => {});
    on(s);
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", () => r()));
  return {
    port: (server.address() as net_node.AddressInfo).port,
    close: () => {
      for (const s of sockets) s.destroy();
      server.close();
    },
  };
}

test("a deadline of 0 or less is refused with the documented usage message", async () => {
  assert.equal(message(await tls.connect("127.0.0.1", 1, 0)), "a TLS dial needs a deadline greater than 0ms, got 0");
  assert.match(message(await tls.connect("127.0.0.1", 1, -5)), /^a TLS dial needs a deadline greater than 0ms/);
});

test("a deadline past 2147483647 ms is refused as a usage error, without the host prefix", async () => {
  const m = message(await tls.connect("127.0.0.1", 1, 2_147_483_648));
  assert.ok(!m.startsWith("127.0.0.1"), m);
  assert.match(m, /2147483647/);
});

test("a peer that accepts and never handshakes is Err once the deadline passes", async () => {
  const p = await peer(() => {});
  try {
    const started = Date.now();
    const m = message(await tls.connect("127.0.0.1", p.port, 200));
    const took = Date.now() - started;
    assert.ok(took >= 190 && took < 5000, `took ${took} ms`);
    assert.match(m, /^127\.0\.0\.1: /);
  } finally {
    p.close();
  }
});

// Documented: the two usage refusals "do not carry the `host: ` prefix the
// network failures use". A failure that arrives on the socket's `error` event
// is passed on as node's message alone.
known("tls-network-error-without-host-prefix", "a refused connection is Err with the host prefix", async () => {
  const p = await peer(() => {});
  const port = p.port;
  p.close();
  await new Promise((r) => setTimeout(r, 20));
  assert.match(message(await tls.connect("127.0.0.1", port, 2000)), /^127\.0\.0\.1: /);
});

test("a peer that answers with something other than TLS is Err, not a throw", async () => {
  const p = await peer((s) => s.end("HTTP/1.1 400 Bad Request\r\n\r\n"));
  try {
    assert.equal((await tls.connect("127.0.0.1", p.port, 2000)).tag, "Err");
  } finally {
    p.close();
  }
});

known("tls-network-error-without-host-prefix", "a failed handshake is Err with the host prefix", async () => {
  const p = await peer((s) => s.end("HTTP/1.1 400 Bad Request\r\n\r\n"));
  try {
    assert.match(message(await tls.connect("127.0.0.1", p.port, 2000)), /^127\.0\.0\.1: /);
  } finally {
    p.close();
  }
});
