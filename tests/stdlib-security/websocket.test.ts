// Security checklist for std/websocket's server: message and handshake size
// limits, and a read timeout for a client that never finishes.
// The bar and the list: ./README.md.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as ws from "../../glyph-compiler/runtime/std/websocket";
import * as net_node from "node:net";
import { raw_exchange, until } from "../stdlib-runtime/ts/harness";

const KEY = "dGhlIHNhbXBsZSBub25jZQ==";
const HANDSHAKE = `GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ${KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n`;

async function listen(
  on: (s: ws.Socket) => void,
  options?: { max_message_bytes?: number; handshake_timeout_ms?: number },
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

/** A masked client frame header announcing `len` payload bytes (mask key zero). */
function header(opcode: number, fin: boolean, len: number): Buffer {
  const b0 = (fin ? 0x80 : 0) | opcode;
  if (len < 126) return Buffer.from([b0, 0x80 | len, 0, 0, 0, 0]);
  if (len < 65536) return Buffer.from([b0, 0x80 | 126, len >> 8, len & 0xff, 0, 0, 0, 0]);
  const h = Buffer.alloc(14);
  h[0] = b0;
  h[1] = 0x80 | 127;
  h.writeBigUInt64BE(BigInt(len), 2);
  return h;
}

/** The close code in the first close frame the server sent, or null. */
function close_code(text: string): number | null {
  const bytes = Buffer.from(text, "latin1");
  const i = bytes.indexOf(Buffer.from("\r\n\r\n"));
  const frames = bytes.subarray(i + 4);
  for (let at = 0; at + 1 < frames.length; ) {
    const op = (frames[at] as number) & 0x0f;
    const len = (frames[at + 1] as number) & 0x7f;
    if (op === 0x8 && len >= 2) return frames.readUInt16BE(at + 2);
    at += 2 + len;
  }
  return null;
}

test("message limit: a frame announcing more than 8 MiB is refused with 1009 before its payload arrives (#416)", async () => {
  let messages = 0;
  let errors = 0;
  const server = await listen((s) => {
    ws.on_message(s, () => messages++);
    ws.on_error(s, () => errors++);
  });
  const r = await raw_exchange(ws.port(server), Buffer.concat([Buffer.from(HANDSHAKE), header(0x1, true, 8 * 1024 * 1024 + 1)]));
  assert.equal(close_code(r.text), 1009);
  assert.equal(r.closed, true);
  assert.equal(messages, 0);
  await until(() => errors === 1);
  await stop(server);
});

test("message limit: max_message_bytes lowers the limit, and a message at the limit is delivered", async () => {
  const got: string[] = [];
  const server = await listen((s) => ws.on_message(s, (t) => got.push(t)), { max_message_bytes: 16 });
  const at = Buffer.concat([header(0x1, true, 16), Buffer.alloc(16, 0x61)]);
  const over = header(0x1, true, 17);
  const r = await raw_exchange(ws.port(server), Buffer.concat([Buffer.from(HANDSHAKE), at, over]));
  assert.deepEqual(got, ["a".repeat(16)]);
  assert.equal(close_code(r.text), 1009);
  await stop(server);
});

test("message limit: fragments that add up past the limit are refused, though each fits", async () => {
  const got: string[] = [];
  const server = await listen((s) => ws.on_message(s, (t) => got.push(t)), { max_message_bytes: 10 });
  const part = (op: number, fin: boolean) => Buffer.concat([header(op, fin, 6), Buffer.alloc(6, 0x62)]);
  const r = await raw_exchange(ws.port(server), Buffer.concat([Buffer.from(HANDSHAKE), part(0x1, false), part(0x0, true)]));
  assert.deepEqual(got, []);
  assert.equal(close_code(r.text), 1009);
  await stop(server);
});

test("message limit: a 64-bit length near 2^63 is refused, not trusted", async () => {
  const server = await listen(() => {});
  const huge = Buffer.alloc(14);
  huge[0] = 0x82;
  huge[1] = 0x80 | 127;
  huge.writeBigUInt64BE(0x7fffffffffffffffn, 2);
  const r = await raw_exchange(ws.port(server), Buffer.concat([Buffer.from(HANDSHAKE), huge]));
  assert.equal(close_code(r.text), 1009);
  await stop(server);
});

test("handshake limit: a handshake request over 16 KiB is answered 431 and closed", async () => {
  const server = await listen(() => assert.fail("no connection should be made"));
  const big = `GET / HTTP/1.1\r\nHost: x\r\nX-Pad: ${"a".repeat(17 * 1024)}`;
  const r = await raw_exchange(ws.port(server), big);
  assert.match(r.text, /^HTTP\/1\.1 431/);
  assert.equal(r.closed, true);
  await stop(server);
});

// A client that connects and sends nothing, or half a request, or a request a
// byte at a time, is answered 408 and closed once the handshake deadline passes
// (G951). The default is 10 seconds; the test lowers it so it is not a wait.
test("read timeout: a client that never finishes the handshake is bounded", async () => {
  const server = await listen(() => assert.fail("no connection should be made"), { handshake_timeout_ms: 200 });
  try {
    for (const sent of ["GET / HTTP/1.1\r\n", ""]) {
      const r = await raw_exchange(ws.port(server), sent, 3000);
      assert.match(r.text, /^HTTP\/1\.1 408 Request Timeout\r\n/);
      assert.equal(r.closed, true);
    }
    // A byte every 50 ms keeps a read timeout from firing; the deadline does not reset.
    const c = net_node.connect(ws.port(server), "127.0.0.1");
    c.on("error", () => {});
    let text = "";
    c.on("data", (d) => (text += d.toString("latin1")));
    const closed = new Promise<void>((r) => c.on("close", () => r()));
    const trickle = setInterval(() => c.writable && c.write("G"), 50);
    await Promise.race([closed, new Promise((r) => setTimeout(r, 3000))]);
    clearInterval(trickle);
    c.destroy();
    assert.match(text, /^HTTP\/1\.1 408/);
  } finally {
    await stop(server);
  }
});
