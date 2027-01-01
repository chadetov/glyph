// Security checklist for std/http and std/fetch: no exception text in a 500,
// body and header limits, header injection, read timeouts.
// The bar and the list: ./README.md.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as http from "../../glyph-compiler/runtime/std/http";
import * as net from "../../glyph-compiler/runtime/std/net";
import * as fetch_ from "../../glyph-compiler/runtime/std/fetch";
import { Ok } from "../../glyph-compiler/runtime/std/result";
import { node_server, raw_exchange } from "../stdlib-runtime/ts/harness";
import type * as node_http from "node:http";

type Handler = Parameters<typeof http.listen>[2];

async function serve(handler: Handler): Promise<{ base: string; port: number; server: net.Server }> {
  const r = await http.listen("127.0.0.1", 0, handler);
  assert.equal(r.tag, "Ok");
  const server = (r as { value: net.Server }).value;
  const port = net.port(server);
  return { base: `http://127.0.0.1:${port}`, port, server };
}

async function stopped(server: net.Server): Promise<void> {
  const done = new Promise<void>((r) => net.on_stop(server, r));
  (server as unknown as { closeAllConnections(): void }).closeAllConnections();
  net.stop(server);
  await done;
}

function quiet<T>(f: () => Promise<T>): Promise<T> {
  const original = console.error;
  console.error = () => {};
  return f().finally(() => (console.error = original));
}

const SECRET = "postgres://admin:hunter2@db.internal:5432/prod?sslkey=/etc/key.pem";

test("500: a thrown Error's message and stack are not in the body (#365)", async () => {
  const { base, server } = await serve(() => {
    throw new Error(SECRET);
  });
  await quiet(async () => {
    const res = await fetch(base + "/x?token=abc");
    assert.equal(res.status, 500);
    const body = await res.text();
    assert.equal(body, '{"error":"internal server error"}');
    for (const leak of ["hunter2", "db.internal", "/etc/key.pem", "Error", "at "]) assert.ok(!body.includes(leak), leak);
    for (const [k, v] of res.headers) assert.ok(!v.includes("hunter2"), k);
  });
  await stopped(server);
});

test("500: a thrown non-Error value and a rejected async handler are not echoed", async () => {
  let n = 0;
  const { base, server } = await serve(async () => {
    n++;
    if (n === 1) throw SECRET;
    return Promise.reject({ detail: SECRET });
  });
  await quiet(async () => {
    for (let i = 0; i < 2; i++) {
      const body = await (await fetch(base)).text();
      assert.equal(body, '{"error":"internal server error"}');
    }
  });
  await stopped(server);
});

test("500: a response the server cannot write is answered without the writer's error text", async () => {
  const { base, server } = await serve(() =>
    Ok({ status: 200, headers: { [`x-${SECRET}`]: "v" }, body: "", raw: "", url: "" }),
  );
  await quiet(async () => {
    const res = await fetch(base);
    assert.equal(res.status, 500);
    const body = await res.text();
    assert.equal(body, '{"error":"internal server error"}');
  });
  await stopped(server);
});

test("500: the stderr line for a throw does not carry the query string", async () => {
  const lines: string[] = [];
  const { base, server } = await serve(() => {
    throw new Error("boom");
  });
  const original = console.error;
  console.error = (...a: unknown[]) => lines.push(a.map(String).join(" "));
  try {
    await (await fetch(base + "/path?token=abc123")).text();
  } finally {
    console.error = original;
  }
  assert.ok(lines.some((l) => l.includes("/path")), lines.join("\n"));
  assert.ok(!lines.some((l) => l.includes("abc123")), lines.join("\n"));
  await stopped(server);
});

test("body limit: a request body over 8 MiB is 413 without reaching the handler", async () => {
  let calls = 0;
  const { base, server } = await serve(() => (calls++, Ok(http.text(200, ""))));
  const res = await fetch(base, { method: "POST", body: new Uint8Array(8 * 1024 * 1024 + 1) });
  assert.equal(res.status, 413);
  assert.equal(calls, 0);
  await stopped(server);
});

test("body limit: a chunked body that grows past 8 MiB is cut off at the limit", async () => {
  let calls = 0;
  const { base, server } = await serve(() => (calls++, Ok(http.text(200, ""))));
  const chunk = new Uint8Array(1024 * 1024);
  let sent = 0;
  const stream = new ReadableStream<Uint8Array>({
    pull(c) {
      if (sent >= 12) return c.close();
      sent++;
      c.enqueue(chunk);
    },
  });
  const res = await fetch(base, { method: "POST", body: stream, duplex: "half" } as RequestInit);
  assert.equal(res.status, 413);
  assert.equal(calls, 0);
  await stopped(server);
});

test("header limit: request headers over node's 16 KiB are refused with 431", async () => {
  const { port, server } = await serve(() => Ok(http.text(200, "")));
  const r = await raw_exchange(port, `GET / HTTP/1.1\r\nHost: x\r\nX-Big: ${"a".repeat(20000)}\r\n\r\n`);
  assert.match(r.text, /^HTTP\/1\.1 431/);
  await stopped(server);
});

test("header injection: CR and LF in a header value are removed, so no header or response is injected", async () => {
  const { base, port, server } = await serve((req) =>
    Ok(http.with_header(http.text(200, "ok"), "x-echo", http.query(req)["v"] ?? "")),
  );
  const payload = encodeURIComponent("a\r\nSet-Cookie: s=1\r\nContent-Length: 0\r\n\r\nHTTP/1.1 200 OK\r\n");
  const res = await fetch(`${base}/?v=${payload}`);
  assert.equal(res.headers.get("set-cookie"), null);
  assert.equal(await res.text(), "ok");
  const raw = await raw_exchange(port, `GET /?v=${payload} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n`);
  assert.equal(raw.text.match(/(^|\r\n)HTTP\/1\.1 /g)?.length, 1, raw.text);
  assert.ok(!/\r\nSet-Cookie:/i.test(raw.text), raw.text);
  await stopped(server);
});

test("header injection: a bare CR, a bare LF and a NUL are each removed", async () => {
  const { base, server } = await serve((req) =>
    Ok(http.with_header(http.text(200, ""), "x-echo", http.query(req)["v"] ?? "")),
  );
  for (const bad of ["a\rb", "a\nb", "a\u0000b"]) {
    const res = await fetch(`${base}/?v=${encodeURIComponent(bad)}`);
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("x-echo"), "ab");
  }
  await stopped(server);
});

test("header injection: CR or LF in a header name is a 500, not a split response or a crash", async () => {
  const { base, server } = await serve(() =>
    Ok(http.with_header(http.text(200, ""), "x-a\r\nSet-Cookie", "s=1")),
  );
  await quiet(async () => {
    const res = await fetch(base);
    assert.equal(res.status, 500);
    assert.equal(res.headers.get("set-cookie"), null);
  });
  await stopped(server);
});

test("header injection: a redirect location built from input cannot add a header", async () => {
  const { base, server } = await serve((req) => Ok(http.redirect(302, http.query(req)["to"] ?? "/")));
  const res = await fetch(`${base}/?to=${encodeURIComponent("/x\r\nSet-Cookie: s=1")}`, { redirect: "manual" });
  assert.equal(res.headers.get("set-cookie"), null);
  assert.equal(res.headers.get("location"), "/xSet-Cookie: s=1");
  await stopped(server);
});

test("read timeout: the server bounds a slow client's headers and whole request", async () => {
  const { server } = await serve(() => Ok(http.text(200, "")));
  const s = server as unknown as node_http.Server;
  assert.ok(s.headersTimeout > 0 && s.headersTimeout <= 60_000, `headersTimeout ${s.headersTimeout}`);
  assert.ok(s.requestTimeout > 0 && s.requestTimeout <= 300_000, `requestTimeout ${s.requestTimeout}`);
  await stopped(server);
});

test("read timeout: a client request is bounded at 30 s by default and times out with kind timeout", async () => {
  assert.equal(fetch_.fetch_of("http://x/", "GET").timeout_ms, 30_000);
  const srv = await node_server((_req, res) => {
    res.writeHead(200);
    res.write("partial");
  });
  try {
    const r = await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), timeout_ms: 200 });
    assert.equal(r.tag, "Err");
    assert.equal((r as { value: fetch_.HttpError }).value.kind, "timeout");
  } finally {
    await srv.close();
  }
});

// The client stops a response body at 8 MiB, the server's own limit on a
// request body, unless the request raises it with `max_body_bytes` (G948).
test("body limit: a client refuses a response body over 8 MiB", async () => {
  const srv = await node_server((_req, res) => {
    res.writeHead(200, { "content-type": "application/octet-stream" });
    res.end(Buffer.alloc(9 * 1024 * 1024, 0x61));
  });
  try {
    const r = await fetch_.get(srv.url);
    assert.equal(r.tag, "Err");
    const e = (r as { value: fetch_.HttpError }).value;
    assert.equal(e.kind, "body_limit");
    assert.equal(e.status, 200);
  } finally {
    await srv.close();
  }
});

// A body with no length that never ends: the read stops past the limit
// rather than collecting until the process runs out of memory.
test("body limit: a client stops reading a body that never ends", async () => {
  let stop = false;
  const srv = await node_server((_req, res) => {
    res.writeHead(200, { "content-type": "application/octet-stream" });
    const chunk = Buffer.alloc(64 * 1024, 0x61);
    const pump = (): void => {
      while (!stop && res.write(chunk)) {}
      if (!stop) res.once("drain", pump);
    };
    res.on("close", () => (stop = true));
    pump();
  });
  try {
    const r = await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), max_body_bytes: 1024 * 1024 });
    assert.equal(r.tag, "Err");
    assert.equal((r as { value: fetch_.HttpError }).value.kind, "body_limit");
  } finally {
    stop = true;
    await srv.close();
  }
});
