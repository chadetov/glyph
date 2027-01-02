// std/fetch against a local node server. Docs: docs/reference/stdlib.md#stdfetch.

import { test } from "node:test";
import assert from "node:assert/strict";
import * as fetch_ from "../../../glyph-compiler/runtime/std/fetch";
import { Some } from "../../../glyph-compiler/runtime/std/option";
import { node_server } from "./harness";
import * as net_node from "node:net";

type R = Awaited<ReturnType<typeof fetch_.get>>;
const ok = (r: R): fetch_.Response => {
  assert.equal(r.tag, "Ok", JSON.stringify(r));
  return (r as { value: fetch_.Response }).value;
};
const err = (r: R): fetch_.HttpError => {
  assert.equal(r.tag, "Err", JSON.stringify(r));
  return (r as { value: fetch_.HttpError }).value;
};

test("fetch_of fills in the verbs' defaults", () => {
  const f = fetch_.fetch_of("http://x/", "PUT");
  assert.deepEqual(f, { url: "http://x/", method: "PUT", body: { tag: "None" }, timeout_ms: 30000, redirect: "follow" });
});

test("each verb sends its method, and a body as JSON with a JSON content type", async () => {
  const srv = await node_server((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      res.setHeader("X-Echo-Type", req.headers["content-type"] ?? "");
      res.end(JSON.stringify({ method: req.method, body }));
    });
  });
  try {
    for (const [verb, call] of [
      ["GET", () => fetch_.get(srv.url)],
      ["POST", () => fetch_.post(srv.url, { a: [1] })],
      ["PUT", () => fetch_.put(srv.url, "s")],
      ["PATCH", () => fetch_.patch(srv.url, 3)],
      ["DELETE", () => fetch_.del(srv.url)],
    ] as const) {
      const resp = ok(await call());
      const got = resp.body as { method: string; body: string };
      assert.equal(got.method, verb);
      if (verb === "POST") {
        assert.equal(got.body, '{"a":[1]}');
        assert.equal(resp.headers["x-echo-type"], "application/json");
      }
      if (verb === "PUT") assert.equal(got.body, '"s"');
      if (verb === "GET" || verb === "DELETE") assert.equal(got.body, "");
    }
  } finally {
    await srv.close();
  }
});

test("head returns the status and headers with an empty body", async () => {
  const srv = await node_server((_req, res) => {
    res.setHeader("X-A", "1");
    res.end("body");
  });
  try {
    const r = ok(await fetch_.head(srv.url));
    assert.equal(r.status, 200);
    assert.equal(r.headers["x-a"], "1");
    assert.equal(r.raw, "");
    assert.equal(r.body, null);
  } finally {
    await srv.close();
  }
});

test("headers arrive lowercased, body is a lossy parse and to_text is the exact text", async () => {
  const bodies: Record<string, string> = { "/n": "42", "/s": '"hi"', "/e": "", "/o": '{ "a" : 1 }', "/t": "plain text" };
  const srv = await node_server((req, res) => {
    res.setHeader("X-Mixed-Case", "v");
    res.end(bodies[req.url ?? ""] ?? "");
  });
  try {
    const n = ok(await fetch_.get(srv.url + "/n"));
    assert.equal(n.body, 42);
    assert.deepEqual({ ...fetch_.to_text(n) }.value, "42");
    assert.equal(n.headers["x-mixed-case"], "v");
    assert.equal(ok(await fetch_.get(srv.url + "/s")).body, "hi");
    assert.equal({ ...fetch_.to_text(ok(await fetch_.get(srv.url + "/s"))) }.value, '"hi"');
    assert.equal(ok(await fetch_.get(srv.url + "/e")).body, null);
    assert.deepEqual(ok(await fetch_.get(srv.url + "/o")).body, { a: 1 });
    assert.equal(ok(await fetch_.get(srv.url + "/o")).raw, '{ "a" : 1 }');
    assert.equal(ok(await fetch_.get(srv.url + "/t")).body, "plain text");
  } finally {
    await srv.close();
  }
});

test("a non-2xx status is Err with kind status, its status and the body as message", async () => {
  const srv = await node_server((_req, res) => {
    res.statusCode = 404;
    res.end("nope");
  });
  try {
    assert.deepEqual(err(await fetch_.get(srv.url)), { status: 404, message: "nope", kind: "status" });
  } finally {
    await srv.close();
  }
});

test("a refused connection is Err with kind network and status 0", async () => {
  const s = net_node.createServer();
  await new Promise<void>((r) => s.listen(0, "127.0.0.1", () => r()));
  const port = (s.address() as net_node.AddressInfo).port;
  await new Promise<void>((r) => s.close(() => r()));
  const e = err(await fetch_.get(`http://127.0.0.1:${port}/`));
  assert.equal(e.kind, "network");
  assert.equal(e.status, 0);
});

test("a peer that never answers is Err with kind timeout after timeout_ms", async () => {
  const srv = await node_server(() => {});
  try {
    const started = Date.now();
    const e = err(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), timeout_ms: 150 }));
    assert.equal(e.kind, "timeout");
    assert.equal(e.status, 0);
    const took = Date.now() - started;
    assert.ok(took >= 140 && took < 5000, `took ${took} ms`);
  } finally {
    await srv.close();
  }
});

test("timeout_ms 0 means no timeout", async () => {
  const srv = await node_server((_req, res) => setTimeout(() => res.end("late"), 200));
  try {
    const r = ok(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), timeout_ms: 0 }));
    assert.equal(r.raw, "late");
  } finally {
    await srv.close();
  }
});

test("a deadline above 2^31-1 ms is Err with kind argument naming the limit, and nothing is sent", async () => {
  let hits = 0;
  const srv = await node_server((_req, res) => {
    hits++;
    res.end();
  });
  try {
    const e = err(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), timeout_ms: 2_147_483_648 }));
    assert.equal(e.kind, "argument");
    assert.equal(e.status, 0);
    assert.match(e.message, /2147483647/);
    assert.equal(hits, 0);
    ok(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), timeout_ms: 2_147_483_647 }));
  } finally {
    await srv.close();
  }
});

test("max_body_bytes: a body of exactly the limit is read, one byte more is Err body_limit naming the url and the limit", async () => {
  const srv = await node_server((req, res) => {
    // The test asks for 16 or 17 bytes; the fixture serves one of those two
    // fixed bodies and never a length the request names.
    const long = new URL(req.url ?? "/", "http://x").searchParams.get("n") === "17";
    res.end(long ? "a".repeat(17) : "a".repeat(16));
  });
  try {
    const at = ok(await fetch_.send({ ...fetch_.fetch_of(`${srv.url}/?n=16`, "GET"), max_body_bytes: 16 }));
    assert.equal(at.raw, "a".repeat(16));
    const url = `${srv.url}/?n=17`;
    const e = err(await fetch_.send({ ...fetch_.fetch_of(url, "GET"), max_body_bytes: 16 }));
    assert.deepEqual(e, {
      status: 200,
      message: `the response body from ${url} is longer than 16 bytes; raise max_body_bytes to read it`,
      kind: "body_limit",
    });
  } finally {
    await srv.close();
  }
});

test("max_body_bytes: a body with no content-length stops past the limit, and a declared length over it is refused unread", async () => {
  let declared_sent = 0;
  const srv = await node_server((req, res) => {
    if (req.url === "/chunked") {
      // No content-length: node sends it chunked.
      res.write("a".repeat(10));
      res.write("a".repeat(10));
      res.end();
      return;
    }
    res.setHeader("content-length", "100000");
    res.flushHeaders();
    // The headers go first; the client should stop on the declared length.
    setTimeout(() => {
      declared_sent++;
      res.end("a".repeat(100000));
    }, 300);
  });
  try {
    const chunked = err(await fetch_.send({ ...fetch_.fetch_of(`${srv.url}/chunked`, "GET"), max_body_bytes: 15 }));
    assert.equal(chunked.kind, "body_limit");
    const started = Date.now();
    const declared = err(await fetch_.send({ ...fetch_.fetch_of(`${srv.url}/declared`, "GET"), max_body_bytes: 1000 }));
    assert.equal(declared.kind, "body_limit");
    assert.ok(Date.now() - started < 250, "the declared length is refused before the body arrives");
    assert.equal(declared_sent, 0);
  } finally {
    await srv.close();
  }
});

test("max_body_bytes: a status that is not ok keeps its status when its body is over the limit", async () => {
  const srv = await node_server((_req, res) => {
    res.statusCode = 503;
    res.end("x".repeat(64));
  });
  try {
    const e = err(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), max_body_bytes: 8 }));
    assert.equal(e.kind, "body_limit");
    assert.equal(e.status, 503);
  } finally {
    await srv.close();
  }
});

test("max_body_bytes must be a whole number of at least 1, else Err argument and nothing is sent", async () => {
  let hits = 0;
  const srv = await node_server((_req, res) => {
    hits++;
    res.end();
  });
  try {
    for (const bad of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY]) {
      const e = err(await fetch_.send({ ...fetch_.fetch_of(srv.url, "GET"), max_body_bytes: bad }));
      assert.equal(e.kind, "argument");
      assert.equal(e.status, 0);
      assert.match(e.message, /max_body_bytes must be a whole number of at least 1/);
    }
    assert.equal(hits, 0);
  } finally {
    await srv.close();
  }
});

test("redirects: follow lands and reports the final url, manual returns the 3xx, error fails", async () => {
  const srv = await node_server((req, res) => {
    if (req.url === "/from") {
      res.statusCode = 302;
      res.setHeader("location", "/to");
      res.end();
      return;
    }
    res.end("landed");
  });
  try {
    const followed = ok(await fetch_.get(srv.url + "/from"));
    assert.equal(followed.raw, "landed");
    assert.equal(followed.url, srv.url + "/to");
    const manual = ok(await fetch_.send({ ...fetch_.fetch_of(srv.url + "/from", "GET"), redirect: "manual" }));
    assert.equal(manual.status, 302);
    assert.equal(manual.headers["location"], "/to");
    const e = err(await fetch_.send({ ...fetch_.fetch_of(srv.url + "/from", "GET"), redirect: "error" }));
    assert.equal(e.kind, "network");
  } finally {
    await srv.close();
  }
});

test("send carries a body given as Some", async () => {
  const srv = await node_server((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => res.end(body));
  });
  try {
    const r = ok(await fetch_.send({ ...fetch_.fetch_of(srv.url, "POST"), body: Some({ x: 1 }) }));
    assert.equal(r.raw, '{"x":1}');
  } finally {
    await srv.close();
  }
});
