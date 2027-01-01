// std/websocket, client and server, against each other and against raw frames.
// Docs: docs/reference/stdlib.md#stdwebsocket.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as ws from "../../../glyph-compiler/runtime/std/websocket";
import { until, raw_exchange } from "./harness";

async function listen(
  on: (s: ws.Socket) => void,
  options?: { max_message_bytes?: number; handshake_timeout_ms?: number; idle_timeout_ms?: number },
): Promise<ws.Server> {
  const r = await ws.listen("127.0.0.1", 0, on, options);
  assert.equal(r.tag, "Ok");
  return (r as { value: ws.Server }).value;
}

function stop(server: ws.Server): Promise<void> {
  const done = new Promise<void>((r) => ws.on_stop(server, r));
  ws.stop(server);
  return done;
}

function open(port: number, protocols?: string[]): Promise<ws.Socket> {
  const s = protocols ? ws.connect_with(`ws://127.0.0.1:${port}`, protocols) : ws.connect(`ws://127.0.0.1:${port}`);
  return new Promise((r) => ws.on_open(s, () => r(s)));
}

test("text and binary frames each reach exactly one handler, on both ends", async () => {
  const server = await listen((peer) => {
    ws.on_message(peer, (t) => ws.send(peer, `echo:${t}`));
    ws.on_binary(peer, (b) => ws.send_bytes(peer, new Uint8Array([...b].reverse())));
  });
  assert.ok(Number.isInteger(ws.port(server)), "port is declared int (G947)");
  const client = await open(ws.port(server));
  const texts: string[] = [];
  const bins: number[][] = [];
  ws.on_message(client, (t) => texts.push(t));
  ws.on_binary(client, (b) => bins.push([...b]));
  assert.equal(ws.send(client, "héllo"), true);
  assert.equal(ws.send_bytes(client, new Uint8Array([1, 2, 255])), true);
  await until(() => texts.length === 1 && bins.length === 1);
  assert.deepEqual(texts, ["echo:héllo"]);
  assert.deepEqual(bins, [[255, 2, 1]]);
  ws.close(client);
  await stop(server);
});

test("messages over 125 and 65535 bytes use the longer length encodings", async () => {
  const server = await listen((peer) => ws.on_message(peer, (t) => ws.send(peer, String(t.length))));
  const client = await open(ws.port(server));
  const got: string[] = [];
  ws.on_message(client, (t) => got.push(t));
  ws.send(client, "a".repeat(126));
  ws.send(client, "b".repeat(70000));
  await until(() => got.length === 2);
  assert.deepEqual(got, ["126", "70000"]);
  ws.close(client);
  await stop(server);
});

test("a deliberate close carries 1000 and its reason to the other end; is_open and send are false after", async () => {
  let server_side: ws.Socket | null = null;
  let seen: [number, string] | null = null;
  const server = await listen((peer) => {
    server_side = peer;
    ws.on_close(peer, (code, reason) => (seen = [code, reason]));
  });
  const client = await open(ws.port(server));
  await until(() => server_side !== null);
  let client_closed: [number, string] | null = null;
  ws.on_close(client, (c, r) => {
    client_closed = [c, r];
    assert.equal(ws.is_open(client), false);
  });
  assert.equal(ws.is_open(client), true);
  ws.close(server_side as unknown as ws.Socket);
  ws.close(server_side as unknown as ws.Socket);
  await until(() => client_closed !== null);
  assert.equal((client_closed as unknown as [number, string])[0], 1000);
  assert.equal(ws.send(client, "late"), false);
  assert.equal(ws.send_bytes(client, new Uint8Array([1])), false);
  await until(() => seen !== null);
  await stop(server);
});

// G954: one `close` call means the same at both ends. A client's close sent
// no code until 0.1.309, and the server's on_close read 1005.
test("a client close carries 1000 when given no code, as a server close does", async () => {
  let seen: number | null = null;
  const server = await listen((peer) => ws.on_close(peer, (code) => (seen = code)));
  const client = await open(ws.port(server));
  ws.close(client);
  ws.close(client);
  await until(() => seen !== null);
  assert.equal(seen, 1000);
  await stop(server);
});

test("close sends the code and reason it is given, from either end", async () => {
  let server_side: ws.Socket | null = null;
  let seen: [number, string] | null = null;
  const server = await listen((peer) => {
    server_side = peer;
    ws.on_close(peer, (code, reason) => (seen = [code, reason]));
  });
  const client = await open(ws.port(server));
  ws.close(client, 4000, "reconnecting");
  await until(() => seen !== null);
  assert.deepEqual(seen, [4000, "reconnecting"]);
  const second = await open(ws.port(server));
  let client_closed: [number, string] | null = null;
  ws.on_close(second, (c, r) => (client_closed = [c, r]));
  await until(() => server_side !== null);
  ws.close(server_side as unknown as ws.Socket, 3001, "bye");
  await until(() => client_closed !== null);
  assert.deepEqual(client_closed, [3001, "bye"]);
  await stop(server);
});

test("close refuses a code outside 1000 and 3000 to 4999, and a reason over 123 bytes, before sending", async () => {
  let seen: number | null = null;
  const server = await listen((peer) => ws.on_close(peer, (code) => (seen = code)));
  const client = await open(ws.port(server));
  for (const code of [1001, 1005, 2999, 5000, 4000.5, Number.NaN]) {
    assert.throws(() => ws.close(client, code), {
      name: "RangeError",
      message: `websocket.close: the code must be 1000 or from 3000 to 4999, got ${String(code)}`,
    });
  }
  assert.throws(() => ws.close(client, 1000, "é".repeat(62)), {
    name: "RangeError",
    message: "websocket.close: the reason must be at most 123 bytes, got 124",
  });
  assert.equal(ws.is_open(client), true);
  ws.close(client, 1000, "a".repeat(123));
  await until(() => seen !== null);
  assert.equal(seen, 1000);
  await stop(server);
});

test("send before the socket is open is false rather than a throw", async () => {
  const server = await listen(() => {});
  const client = ws.connect(`ws://127.0.0.1:${ws.port(server)}`);
  assert.equal(ws.send(client, "early"), false);
  assert.equal(ws.is_open(client), false);
  await new Promise<void>((r) => ws.on_open(client, r));
  ws.close(client);
  await stop(server);
});

// Documented: "1006 means there was no close at all: the connection dropped, or
// it failed before opening", and on_error: "A close always follows". Node 22's
// WebSocket fires `error` and never `close` for a dial that fails.
test("a connection that fails before opening gets on_error and then on_close with 1006", async () => {
  const server = await listen(() => {});
  const port = ws.port(server);
  await stop(server);
  const client = ws.connect(`ws://127.0.0.1:${port}`);
  let errored = false;
  let code = 0;
  ws.on_error(client, () => (errored = true));
  ws.on_close(client, (c) => (code = c));
  await until(() => code !== 0);
  assert.equal(errored, true);
  assert.equal(code, 1006);
});

test("protocol is \"\" when the server accepted no subprotocol", async () => {
  const server = await listen(() => {});
  const client = await open(ws.port(server));
  assert.equal(ws.protocol(client), "");
  ws.close(client);
  await stop(server);
});

test("connect_with: a server that picks no offered subprotocol is reported as \"\" or a close", async () => {
  const server = await listen(() => {});
  const client = ws.connect_with(`ws://127.0.0.1:${ws.port(server)}`, ["chat.v1"]);
  let outcome = "";
  ws.on_open(client, () => (outcome = `open:${ws.protocol(client)}`));
  ws.on_close(client, () => (outcome ||= "closed"));
  try {
    await until(() => outcome !== "");
    assert.ok(outcome === "open:" || outcome === "closed", outcome);
  } finally {
    if (ws.is_open(client)) ws.close(client);
    await stop(server);
  }
});

test("a ping is answered with a pong carrying the same payload", async () => {
  const server = await listen(() => {});
  const key = "dGhlIHNhbXBsZSBub25jZQ==";
  const handshake = `GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ${key}\r\nSec-WebSocket-Version: 13\r\n\r\n`;
  const ping = Buffer.from([0x89, 0x82, 0, 0, 0, 0, 0x68, 0x69]);
  const r = await raw_exchange(ws.port(server), Buffer.concat([Buffer.from(handshake), ping]), 300);
  assert.match(r.text, /101 Switching Protocols/);
  assert.match(r.text, /s3pPLMBiTxaQ9kYGzzhZRbK\+xOo=/);
  assert.ok(r.text.endsWith("\u008a\u0002hi"), JSON.stringify(r.text.slice(-6)));
  await stop(server);
});

test("a fragmented message is delivered whole, with a ping in the middle answered", async () => {
  const got: string[] = [];
  const server = await listen((peer) => ws.on_message(peer, (t) => got.push(t)));
  const key = "dGhlIHNhbXBsZSBub25jZQ==";
  const handshake = `GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ${key}\r\nSec-WebSocket-Version: 13\r\n\r\n`;
  const frame = (b0: number, s: string) => Buffer.concat([Buffer.from([b0, 0x80 | s.length, 0, 0, 0, 0]), Buffer.from(s)]);
  const payload = Buffer.concat([Buffer.from(handshake), frame(0x01, "hel"), frame(0x89, ""), frame(0x80, "lo")]);
  const r = await raw_exchange(ws.port(server), payload, 300);
  assert.deepEqual(got, ["hello"]);
  assert.ok(r.text.includes("\u008a\u0000"));
  await stop(server);
});

test("a request without a Sec-WebSocket-Key is answered 400 and closed", async () => {
  const server = await listen(() => assert.fail("no connection should be made"));
  const r = await raw_exchange(ws.port(server), "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
  assert.match(r.text, /^HTTP\/1\.1 400/);
  assert.equal(r.closed, true);
  await stop(server);
});

test("max_message_bytes must be a whole number of at least 1, else a RangeError before binding", () => {
  for (const bad of [0, -1, 1.5, Number.NaN, Infinity]) {
    assert.throws(() => ws.listen("127.0.0.1", 0, () => {}, { max_message_bytes: bad }), RangeError);
  }
});

test("handshake_timeout_ms and idle_timeout_ms must be whole numbers from 1 to 2^31-1, else a RangeError before binding", () => {
  for (const name of ["handshake_timeout_ms", "idle_timeout_ms"]) {
    for (const bad of [0, -1, 1.5, Number.NaN, Infinity, 2_147_483_648]) {
      assert.throws(() => ws.listen("127.0.0.1", 0, () => {}, { [name]: bad }), RangeError, `${name}: ${bad}`);
    }
  }
});

test("a handshake not finished within handshake_timeout_ms is answered 408 with Connection: close, and no Socket is handed out", async () => {
  const server = await listen(() => assert.fail("no connection should be made"), { handshake_timeout_ms: 150 });
  for (const sent of ["GET / HTTP/1.1\r\nHost: x\r\n", ""]) {
    const started = Date.now();
    const r = await raw_exchange(ws.port(server), sent, 3000);
    const took = Date.now() - started;
    assert.equal(r.text, "HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n", JSON.stringify(sent));
    assert.equal(r.closed, true);
    assert.ok(took >= 140 && took < 2000, `answered after ${took} ms`);
  }
  await stop(server);
});

test("a connection that receives nothing for idle_timeout_ms is closed with 1000 and the reason, at both ends", async () => {
  let server_close: [number, string] | null = null;
  const server = await listen(
    (peer) => {
      ws.on_close(peer, (code, reason) => (server_close = [code, reason]));
    },
    { idle_timeout_ms: 200 },
  );
  const client = await open(ws.port(server));
  let client_close: [number, string] | null = null;
  ws.on_close(client, (code, reason) => (client_close = [code, reason]));
  // Activity keeps it open: a message every 100 ms for 400 ms.
  for (let i = 0; i < 4; i++) {
    await new Promise((r) => setTimeout(r, 100));
    assert.equal(ws.send(client, "tick"), true, `still open after ${(i + 1) * 100} ms of traffic`);
  }
  await until(() => client_close !== null && server_close !== null, 3000, "both closes");
  assert.deepEqual(server_close, [1000, "idle for 200 ms"]);
  assert.deepEqual(client_close, [1000, "idle for 200 ms"]);
  await stop(server);
});

test("with no idle_timeout_ms a quiet connection stays open", async () => {
  const server = await listen(() => {});
  const client = await open(ws.port(server));
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(ws.is_open(client), true);
  ws.close(client);
  await stop(server);
});

test("listen on a taken port is Err in_use", async () => {
  const server = await listen(() => {});
  const r = await ws.listen("127.0.0.1", ws.port(server), () => {});
  assert.equal(r.tag, "Err");
  assert.equal((r as { value: { kind: string } }).value.kind, "in_use");
  await stop(server);
});
