// std/net. Docs: docs/reference/stdlib.md#stdnet.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as net from "../../../glyph-compiler/runtime/std/net";
import * as net_node from "node:net";
import { until, delay, known } from "./harness";

async function listen(on: (s: net.Socket) => void): Promise<net.Server> {
  const r = await net.listen("127.0.0.1", 0, on);
  assert.equal(r.tag, "Ok");
  return (r as { value: net.Server }).value;
}

function stop(server: net.Server): Promise<void> {
  const done = new Promise<void>((r) => net.on_stop(server, r));
  net.stop(server);
  return done;
}

test("listen resolves when bound; port reports the picked port; stop twice is safe; on_stop fires", async () => {
  const server = await listen(() => {});
  assert.ok(net.port(server) > 0);
  assert.ok(Number.isInteger(net.port(server)), "port is declared int (G947)");
  let stops = 0;
  net.on_stop(server, () => stops++);
  net.stop(server);
  net.stop(server);
  await until(() => stops === 1);
});

test("listen on a taken port is Err in_use with the errno, and a bad port is Err, not a throw", async () => {
  const server = await listen(() => {});
  const r = await net.listen("127.0.0.1", net.port(server), () => {});
  assert.equal(r.tag, "Err");
  const e = (r as { value: net.ServerError }).value;
  assert.equal(e.kind, "in_use");
  assert.equal(e.code, "EADDRINUSE");
  assert.ok(e.message.length > 0);
  const bad = await net.listen("127.0.0.1", 65536, () => {});
  assert.equal(bad.tag, "Err");
  assert.equal((bad as { value: net.ServerError }).value.kind, "other");
  await stop(server);
});

test("stop is graceful: an open connection keeps working until it ends", async () => {
  let peer: net.Socket | null = null;
  const server = await listen((s) => {
    peer = s;
    net.on_text(s, (t) => net.send(s, t.toUpperCase()));
  });
  const client = net.connect("127.0.0.1", net.port(server));
  let got = "";
  net.on_text(client, (t) => (got += t));
  await new Promise<void>((r) => net.on_connect(client, r));
  await until(() => peer !== null);
  let stopped = false;
  net.on_stop(server, () => (stopped = true));
  net.stop(server);
  net.send(client, "still here");
  await until(() => got === "STILL HERE");
  assert.equal(stopped, false);
  net.close(client);
  await until(() => stopped);
});

test("connect, on_connect, send, on_text, close and on_close round-trip text", async () => {
  const server = await listen((s) => net.on_text(s, (t) => net.send(s, `echo:${t}`)));
  const client = net.connect("127.0.0.1", net.port(server));
  let got = "";
  let closed = false;
  net.on_text(client, (t) => {
    got += t;
    if (got === "echo:hi") net.close(client);
  });
  net.on_close(client, () => (closed = true));
  net.on_connect(client, () => net.send(client, "hi"));
  await until(() => closed);
  assert.equal(got, "echo:hi");
  await stop(server);
});

test("on_text holds a character split across packets and emits it whole", async () => {
  const euro = Buffer.from("€");
  const server = await listen(async (s) => {
    const raw = s as unknown as net_node.Socket;
    raw.write(euro.subarray(0, 1));
    await delay(30);
    raw.write(euro.subarray(1));
    await delay(30);
    raw.end();
  });
  const client = net.connect("127.0.0.1", net.port(server));
  const pieces: string[] = [];
  let closed = false;
  net.on_text(client, (t) => pieces.push(t));
  net.on_close(client, () => (closed = true));
  await until(() => closed);
  assert.deepEqual(pieces, ["€"]);
  await stop(server);
});

test("on_text reports an incomplete character at close as a replacement character", async () => {
  const server = await listen((s) => {
    const raw = s as unknown as net_node.Socket;
    raw.end(Buffer.from([0x61, 0xe2, 0x82]));
  });
  const client = net.connect("127.0.0.1", net.port(server));
  let text = "";
  let closed = false;
  net.on_text(client, (t) => (text += t));
  net.on_close(client, () => (closed = true));
  await until(() => closed);
  assert.equal(text, "a�");
  await stop(server);
});

test("on_data gets the octets untouched, alongside on_text; send_bytes writes octets", async () => {
  const server = await listen((s) => net.send_bytes(s, new Uint8Array([0, 255, 0xe2, 0x82, 0xac])));
  const client = net.connect("127.0.0.1", net.port(server));
  const octets: number[] = [];
  let text = "";
  net.on_data(client, (b) => octets.push(...b));
  net.on_text(client, (t) => (text += t));
  await until(() => octets.length === 5);
  assert.deepEqual(octets, [0, 255, 0xe2, 0x82, 0xac]);
  assert.equal(text, "\u0000�€");
  net.destroy(client);
  await stop(server);
});

test("on_error reports a refused connection, and on_close follows", async () => {
  const s = net_node.createServer();
  await new Promise<void>((r) => s.listen(0, "127.0.0.1", () => r()));
  const port = (s.address() as net_node.AddressInfo).port;
  await new Promise<void>((r) => s.close(() => r()));
  const client = net.connect("127.0.0.1", port);
  let message = "";
  let closed = false;
  net.on_error(client, (m) => (message = m));
  net.on_close(client, () => (closed = true));
  await until(() => closed);
  assert.match(message, /ECONNREFUSED/);
});

test("peer_address and peer_port are Some while connected", async () => {
  let seen: net.Socket | null = null;
  const server = await listen((s) => (seen = s));
  const client = net.connect("127.0.0.1", net.port(server));
  await new Promise<void>((r) => net.on_connect(client, r));
  await until(() => seen !== null);
  const addr = net.peer_address(seen as unknown as net.Socket);
  assert.equal(addr.tag, "Some");
  assert.match((addr as { value: string }).value, /127\.0\.0\.1/);
  const port = net.peer_port(client);
  assert.deepEqual({ ...port }, { tag: "Some", value: net.port(server) });
  assert.ok(Number.isInteger((port as { value: number }).value), "peer_port is declared Option<int> (G947)");
  net.destroy(client);
  await stop(server);
});

// Documented: "The peer's address, or `None` once the socket has closed."
// Node keeps the address it read on a destroyed socket.
known("net-peer-address-after-close", "peer_address and peer_port are None once the socket has closed", async () => {
  const server = await listen(() => {});
  try {
    const client = net.connect("127.0.0.1", net.port(server));
    await new Promise<void>((r) => net.on_connect(client, r));
    assert.equal(net.peer_address(client).tag, "Some");
    let closed = false;
    net.on_close(client, () => (closed = true));
    net.destroy(client);
    await until(() => closed);
    assert.equal(net.peer_address(client).tag, "None");
    assert.equal(net.peer_port(client).tag, "None");
  } finally {
    await stop(server);
  }
});

test("no_delay can be switched on and off on a connected socket", async () => {
  const server = await listen(() => {});
  const client = net.connect("127.0.0.1", net.port(server));
  await new Promise<void>((r) => net.on_connect(client, r));
  net.no_delay(client, true);
  net.no_delay(client, false);
  net.destroy(client);
  await stop(server);
});

test("destroy drops queued writes; close flushes them", async () => {
  const received: string[] = [];
  const server = await listen((s) => {
    let got = "";
    net.on_text(s, (t) => (got += t));
    net.on_close(s, () => received.push(got));
  });
  const a = net.connect("127.0.0.1", net.port(server));
  net.on_connect(a, () => {
    net.send(a, "flushed");
    net.close(a);
  });
  await until(() => received.length === 1);
  assert.equal(received[0], "flushed");
  const b = net.connect("127.0.0.1", net.port(server));
  net.on_error(b, () => {});
  net.send(b, "x".repeat(1 << 20));
  net.destroy(b);
  await delay(100);
  assert.ok(received.length <= 2);
  if (received.length === 2) assert.ok((received[1] ?? "").length < 1 << 20);
  await stop(server);
});

test("a peer that resets an accepted connection does not end the process", async () => {
  const server = await listen(() => {});
  const raw = net_node.connect(net.port(server), "127.0.0.1");
  await new Promise<void>((r) => raw.on("connect", () => r()));
  raw.resetAndDestroy();
  await delay(50);
  await stop(server);
});

test("on_server_error is registered without error and a server error after the bind does not throw", async () => {
  const server = await listen(() => {});
  const errors: net.ServerError[] = [];
  net.on_server_error(server, (e) => errors.push(e));
  (server as unknown as net_node.Server).emit("error", Object.assign(new Error("boom"), { code: "EMFILE" }));
  assert.equal(errors.length, 1);
  assert.equal(errors[0]?.code, "EMFILE");
  assert.equal(errors[0]?.kind, "other");
  await stop(server);
});
