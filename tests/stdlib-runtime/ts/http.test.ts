// std/http's server and its client names. Docs: docs/reference/stdlib.md#stdhttp.
// The pure request helpers (query, path, form, header, ...) are Glyph examples
// in ../glyph/src/http.glyph.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as http from "../../../glyph-compiler/runtime/std/http";
import * as net from "../../../glyph-compiler/runtime/std/net";
import * as html from "../../../glyph-compiler/runtime/std/html";
import { Ok, Err } from "../../../glyph-compiler/runtime/std/result";
import { node_server, raw_exchange } from "./harness";

type Handler = Parameters<typeof http.listen>[2];

async function serve(handler: Handler): Promise<{ base: string; server: net.Server }> {
  const r = await http.listen("127.0.0.1", 0, handler);
  assert.equal(r.tag, "Ok");
  const server = (r as { value: net.Server }).value;
  return { base: `http://127.0.0.1:${net.port(server)}`, server };
}

async function stopped(server: net.Server): Promise<void> {
  const done = new Promise<void>((r) => net.on_stop(server, r));
  (server as unknown as { closeAllConnections(): void }).closeAllConnections();
  net.stop(server);
  await done;
}

test("listen resolves Ok once bound, on the port 0 picked", async () => {
  const { base, server } = await serve(() => Ok(http.text(200, "up")));
  assert.notEqual(net.port(server), 0);
  const res = await fetch(base);
  assert.equal(await res.text(), "up");
  await stopped(server);
});

test("listen on a port in use is Err with kind in_use", async () => {
  const { server } = await serve(() => Ok(http.text(200, "")));
  const second = await http.listen("127.0.0.1", net.port(server), () => Ok(http.text(200, "")));
  assert.equal(second.tag, "Err");
  const e = (second as { value: net.ServerError }).value;
  assert.equal(e.kind, "in_use");
  assert.equal(e.code, "EADDRINUSE");
  await stopped(server);
});

test("listen on a port above 65535 is Err rather than a throw (#430)", async () => {
  const r = await http.listen("127.0.0.1", 70000, () => Ok(http.text(200, "")));
  assert.equal(r.tag, "Err");
  assert.equal((r as { value: net.ServerError }).value.kind, "other");
});

test("listen on an address the machine does not have is Err with kind unavailable", async () => {
  const r = await http.listen("192.0.2.1", 0, () => Ok(http.text(200, "")));
  assert.equal(r.tag, "Err");
  assert.equal((r as { value: net.ServerError }).value.kind, "unavailable");
});

test("a handler's Ok is written with its own status, a 404 included", async () => {
  const { base, server } = await serve(() => Ok(http.text(404, "not here")));
  const res = await fetch(base);
  assert.equal(res.status, 404);
  assert.equal(await res.text(), "not here");
  await stopped(server);
});

test("a handler's Err(message) is a 500 whose body is {\"error\": message}", async () => {
  const { base, server } = await serve(() => Err("db down"));
  const res = await fetch(base);
  assert.equal(res.status, 500);
  assert.deepEqual(await res.json(), { error: "db down" });
  await stopped(server);
});

test("an async handler is awaited", async () => {
  const { base, server } = await serve(async () => {
    await new Promise((r) => setTimeout(r, 10));
    return Ok(http.json(201, { made: true }));
  });
  const res = await fetch(base);
  assert.equal(res.status, 201);
  assert.deepEqual(await res.json(), { made: true });
  await stopped(server);
});

test("a handler that throws gets a 500 with no exception text, and the server keeps serving", async () => {
  let calls = 0;
  const { base, server } = await serve(() => {
    calls++;
    if (calls === 1) throw new Error("secret at /srv/db?token=abc");
    return Ok(http.text(200, "fine"));
  });
  const original = console.error;
  console.error = () => {};
  try {
    const res = await fetch(base);
    assert.equal(res.status, 500);
    const body = await res.text();
    assert.deepEqual(JSON.parse(body), { error: "internal server error" });
    assert.ok(!body.includes("secret"));
    assert.equal(await (await fetch(base)).text(), "fine");
  } finally {
    console.error = original;
  }
  await stopped(server);
});

for (const [name, resp] of [
  ["status 0 (#414)", { status: 0, headers: {}, body: "x", raw: "x", url: "" }],
  ["status 1000", { status: 1000, headers: {}, body: "x", raw: "x", url: "" }],
  ["a header name with a space", { status: 200, headers: { "bad name": "v" }, body: "x", raw: "x", url: "" }],
  ["a body JSON cannot encode", { status: 200, headers: {}, body: { n: 10n }, raw: "", url: "" }],
] as const) {
  test(`a response with ${name} is answered 500 and the server stays up`, async () => {
    let calls = 0;
    const { base, server } = await serve(() => {
      calls++;
      return calls === 1 ? Ok(resp as unknown as http.Response) : Ok(http.text(200, "alive"));
    });
    const original = console.error;
    console.error = () => {};
    try {
      const res = await fetch(base);
      assert.equal(res.status, 500);
      assert.deepEqual(await res.json(), { error: "internal server error" });
      assert.equal(await (await fetch(base)).text(), "alive");
    } finally {
      console.error = original;
    }
    await stopped(server);
  });
}

test("json, text, html and redirect set their documented content type and headers", async () => {
  const routes: Record<string, http.Response> = {
    "/json": http.json(200, { a: [1, 2] }),
    "/text": http.text(200, "plain"),
    "/html": http.html(200, html.markup("<b>hi</b>")),
    "/redirect": http.redirect(302, "/json"),
    "/bare-string": { status: 200, headers: {}, body: "s", raw: "s", url: "" },
    "/bare-object": { status: 200, headers: {}, body: { k: 1 }, raw: "", url: "" },
  };
  const { base, server } = await serve((req) => Ok(routes[http.path(req)] ?? http.text(404, "")));
  const ct = async (p: string) => (await fetch(base + p, { redirect: "manual" })).headers.get("content-type");
  assert.equal(await ct("/json"), "application/json");
  assert.equal(await ct("/text"), "text/plain; charset=utf-8");
  assert.equal(await ct("/html"), "text/html; charset=utf-8");
  assert.equal(await ct("/bare-string"), "text/plain; charset=utf-8");
  assert.equal(await ct("/bare-object"), "application/json");
  assert.equal(await (await fetch(base + "/html")).text(), "<b>hi</b>");
  assert.deepEqual(await (await fetch(base + "/json")).json(), { a: [1, 2] });
  const r = await fetch(base + "/redirect", { redirect: "manual" });
  assert.equal(r.status, 302);
  assert.equal(r.headers.get("location"), "/json");
  assert.equal(await r.text(), "");
  await stopped(server);
});

test("with_header replaces a header of the same name case-insensitively and returns a copy", () => {
  const base = http.text(200, "x");
  const next = http.with_header(base, "Content-Type", "text/csv");
  assert.deepEqual(next.headers, { "Content-Type": "text/csv" });
  assert.deepEqual(base.headers, { "content-type": "text/plain; charset=utf-8" });
  const two = http.with_header(next, "cache-control", "no-store");
  assert.equal(two.headers["cache-control"], "no-store");
  assert.equal(two.status, 200);
  assert.equal(two.body, "x");
});

test("CR, LF and characters above U+00FF are removed from header values on the wire", async () => {
  const { base, server } = await serve((req) =>
    Ok(http.redirect(302, `/next?to=${http.query(req)["to"] ?? ""}`)),
  );
  const attack = encodeURIComponent("a\r\nSet-Cookie: evil=1\r\n\r\nbody");
  const r = await fetch(`${base}/?to=${attack}`, { redirect: "manual" });
  assert.equal(r.status, 302);
  assert.equal(r.headers.get("set-cookie"), null);
  assert.equal(r.headers.get("location"), "/next?to=aSet-Cookie: evil=1body");
  const emoji = await fetch(`${base}/?to=${encodeURIComponent("café\u{1F600}")}`, { redirect: "manual" });
  assert.equal(emoji.status, 302);
  assert.equal(Buffer.from(emoji.headers.get("location") ?? "", "latin1").toString("latin1"), "/next?to=café");
  await stopped(server);
});

test("the request carries method, url, lowercased headers, a parsed body and the raw text", async () => {
  let seen: http.Request | null = null;
  const { base, server } = await serve((req) => {
    seen = req;
    return Ok(http.text(200, ""));
  });
  await fetch(`${base}/a/b?x=1`, {
    method: "POST",
    headers: { "X-Thing": "v", "content-type": "application/json" },
    body: '{"k":  [1, 2]}',
  });
  const req = seen as unknown as http.Request;
  assert.equal(req.method, "POST");
  assert.equal(req.url, "/a/b?x=1");
  assert.equal(req.headers["x-thing"], "v");
  assert.deepEqual(req.body, { k: [1, 2] });
  assert.equal(http.raw(req), '{"k":  [1, 2]}');
  await fetch(base, { method: "POST", body: "not json" });
  assert.equal((seen as unknown as http.Request).body, "not json");
  await fetch(base);
  assert.equal((seen as unknown as http.Request).body, null);
  assert.equal((seen as unknown as http.Request).raw, "");
  await fetch(base, { method: "POST", body: new Uint8Array([0x61, 0xff, 0x62]) });
  assert.equal((seen as unknown as http.Request).raw, "a�b");
  await stopped(server);
});

test("a request body over 8 MiB is answered 413 and the handler is not called", async () => {
  let calls = 0;
  const { base, server } = await serve(() => {
    calls++;
    return Ok(http.text(200, ""));
  });
  const over = await fetch(base, { method: "POST", body: new Uint8Array(8 * 1024 * 1024 + 1) });
  assert.equal(over.status, 413);
  assert.equal(await over.text(), "request body too large");
  assert.equal(calls, 0);
  const at = await fetch(base, { method: "POST", body: new Uint8Array(8 * 1024 * 1024) });
  assert.equal(at.status, 200);
  assert.equal(calls, 1);
  await stopped(server);
});

test("a body of multi-byte characters is limited by bytes, not characters", async () => {
  let calls = 0;
  const { base, server } = await serve(() => {
    calls++;
    return Ok(http.text(200, ""));
  });
  const third = Math.floor((8 * 1024 * 1024) / 3) + 1;
  const res = await fetch(base, { method: "POST", body: "€".repeat(third) });
  assert.equal(res.status, 413);
  assert.equal(calls, 0);
  await stopped(server);
});

test("a client that leaves mid-body does not take the server down", async () => {
  const { base, server } = await serve(() => Ok(http.text(200, "ok")));
  const port = Number(new URL(base).port);
  await raw_exchange(port, "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\nshort", 100);
  assert.equal(await (await fetch(base)).text(), "ok");
  await stopped(server);
});

test("the client names are std/fetch's: get, post, put, patch, del, head, send, fetch_of, to_text", async () => {
  const srv = await node_server((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ method: req.method, body }));
    });
  });
  try {
    for (const [verb, call] of [
      ["GET", () => http.get(srv.url)],
      ["POST", () => http.post(srv.url, { a: 1 })],
      ["PUT", () => http.put(srv.url, { a: 1 })],
      ["PATCH", () => http.patch(srv.url, { a: 1 })],
      ["DELETE", () => http.del(srv.url)],
    ] as const) {
      const r = await call();
      assert.equal(r.tag, "Ok");
      const resp = (r as { value: http.Response }).value;
      assert.equal((resp.body as { method: string }).method, verb);
      assert.equal(http.to_text(resp).tag, "Ok");
    }
    const h = await http.head(srv.url);
    assert.equal(h.tag, "Ok");
    assert.equal((h as { value: http.Response }).value.raw, "");
    const f = http.fetch_of(srv.url, "GET");
    assert.equal(f.timeout_ms, 30000);
    assert.equal(f.redirect, "follow");
    const s = await http.send(f);
    assert.equal(s.tag, "Ok");
  } finally {
    await srv.close();
  }
});
