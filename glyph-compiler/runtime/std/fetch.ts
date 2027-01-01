// std/fetch — an HTTP client over the host's `fetch`, on any host (D96).
//
// Every call is async and returns a `Result`; a Glyph caller `await`s it. A
// thrown fetch, a non-2xx status, a request that outlived its deadline and an
// argument the request cannot carry each become `Err(HttpError)`, told apart by
// `kind`.
//
// The module imports nothing from node, so a bundler can take it into a page.
// `std/http` used to own this half, and it loads `node:http` for its server,
// which made it impossible to bundle for a browser even when a page only
// wanted the client. `std/http`'s client names are now second names for these
// declarations, and its client functions call the ones below, so the two
// modules share one implementation and one set of types.
//
// What a browser does differently, by design rather than by accident: a CORS
// refusal and an offline host both arrive as a thrown fetch, so both are
// `kind: "network"` with the browser's message. A `manual` redirect is hidden
// from a page (the response is an `opaqueredirect` with status 0 and no
// `location`), so it is an `Err` with `kind: "status"` that says so, never an
// `Ok` with a status of 0.

import { type Result, Ok, Err } from "./result";
import { type Option, Some, None } from "./option";

/// An HTTP response: what a client call resolves to, and what a `std/http`
/// handler returns. `headers` is required, not optional. A response always has
/// a header set, and reading `resp.headers` should never need an absence
/// check.
export type Response = {
  status: number;
  headers: Record<string, string>;
  body: unknown;
  /// The unparsed response body exactly as received. `body` is
  /// `parse_body(raw)`, which is lossy: a `text/plain` body of `42` parses to
  /// the number 42 and a body of `"hi"` to the string `hi`, so the parsed value
  /// cannot tell you what the server actually sent. `to_text` reads this.
  /// Empty string when there is no body.
  raw: string;
  /// The URL the response actually came from. After a followed redirect this is
  /// where you landed, not where you asked, which is the only way a client can
  /// tell it was redirected at all. Empty for a response a handler builds:
  /// nothing has been fetched.
  url: string;
};

/// Why a request failed, following `FsError.kind`: the reason is a value you
/// match on, not a string you parse. `timeout` is the request this client
/// aborted because it outlived its budget; `network` is one that never got an
/// answer (DNS, refused connection, and in a browser a CORS refusal or an
/// offline host); `status` is a response that arrived and was not ok. `argument`
/// is a request that was never issued because one of its arguments was invalid
/// (a deadline `setTimeout` cannot hold); it is the caller's bug, not the
/// network's. `body_limit` is a response whose body was longer than the
/// request's `max_body_bytes`: the read stopped there, and `status` is the
/// response's own. Fetching it again fetches the same body, so it is not an
/// outage to retry.
export type HttpErrorKind = "timeout" | "network" | "status" | "argument" | "body_limit";

export type HttpError = { status: number; message: string; kind: HttpErrorKind };

/// What to do with a 3xx. `follow` is fetch's default and what `get`/`post` do.
/// `manual` returns the redirect response itself, so `status` and the
/// `location` header are readable; a browser hides both, so there it is an
/// `Err`. `error` fails the call instead.
export type RedirectPolicy = "follow" | "manual" | "error";

/// One request, spelled out. `send` takes this rather than a pile of optional
/// arguments: an optional trailing parameter is exactly the shape Glyph's
/// checker cannot model, and a request that cannot be bounded is not a request
/// you can ship.
///
/// `timeout_ms` defaults to 30 000 (`fetch_of` fills it in, and every verb
/// builds its request through `fetch_of`), so a request nobody bounded fails
/// with `kind: "timeout"` after thirty seconds rather than waiting for a peer
/// that accepted the connection and will never answer. `timeout_ms` of 0 means
/// no timeout; write it at the call site when that is what you mean, so the
/// opt-out is one greppable literal. A deadline above 2 147 483 647 (2^31-1,
/// the most `setTimeout` can hold) is refused with an `Err` of
/// `kind: "argument"` naming the limit.
///
/// `max_body_bytes` is the longest response body the call reads, 8 MiB
/// (8 388 608 bytes) when left out. A longer body stops the read and is an
/// `Err` of `kind: "body_limit"`, so a server that answers with more than that,
/// or streams without end, cannot make the program hold all of it. It must be a
/// whole number of at least 1; anything else is an `Err` of `kind: "argument"`.
/// There is no setting for no limit: raise it to the largest body you expect.
export type Fetch = {
  url: string;
  method: string;
  body: Option<unknown>;
  timeout_ms: number;
  redirect: RedirectPolicy;
  max_body_bytes?: number;
};

/// The deadline a request carries when nobody set one: thirty seconds. G127's
/// argument for `tls.connect` holds here too, "a bound nobody passes is a bound
/// nobody has", and every HTTP request crosses a network.
const DEFAULT_TIMEOUT_MS = 30_000;

/// The largest delay `setTimeout` holds without clamping: 2^31-1 milliseconds,
/// a little under 25 days. The same guard `std/tls` carries.
const MAX_TIMEOUT_MS = 2_147_483_647;

/// The longest response body a request reads when nobody set one: the same
/// 8 MiB `std/http` allows a request body (G948).
const DEFAULT_MAX_BODY_BYTES = 8 * 1024 * 1024;

/// What a browser's `manual` redirect turns into. The page sees status 0 and
/// no `location`, so there is nothing to hand back that a caller could act on.
const OPAQUE_REDIRECT_MESSAGE = "a browser hides a redirect's target; use \"follow\" or \"error\"";

/// A `Fetch` with the defaults every verb uses: follow redirects, the default
/// deadline, no body. Build on it rather than writing all five fields every
/// time, and change `timeout_ms` on it when the default is not the bound you
/// want.
export function fetch_of(url: string, method: string): Fetch {
  return { url, method, body: None, timeout_ms: DEFAULT_TIMEOUT_MS, redirect: "follow" };
}

/// Issue a request under the bounds it carries. A timeout aborts the request
/// rather than abandoning it: `task.race` leaves the loser in flight, which is
/// the thing `std/task`'s own scope rule exists to prevent.
export async function send(f: Fetch): Promise<Result<Response, HttpError>> {
  return request(f.url, f.method, f.body.tag === "Some" ? f.body.value : undefined, {
    timeout_ms: f.timeout_ms,
    redirect: f.redirect,
    max_body_bytes: f.max_body_bytes ?? DEFAULT_MAX_BODY_BYTES,
  });
}

// The six verbs are `send` over a `fetch_of` request, so the default deadline
// and redirect policy are written once, in `fetch_of`, and a verb cannot drift
// from them. `every_http_verb_takes_its_deadline_from_fetch_of` in the CLI
// tests holds this shape.

/// A HEAD request: the status and headers with no body fetched.
export async function head(url: string): Promise<Result<Response, HttpError>> {
  return send(fetch_of(url, "HEAD"));
}

export async function get(url: string): Promise<Result<Response, HttpError>> {
  return send(fetch_of(url, "GET"));
}

export async function post(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return send({ ...fetch_of(url, "POST"), body: Some(body) });
}

export async function put(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return send({ ...fetch_of(url, "PUT"), body: Some(body) });
}

export async function patch(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return send({ ...fetch_of(url, "PATCH"), body: Some(body) });
}

// `del`, not `delete`: `delete` is a reserved word and cannot be an import name.
export async function del(url: string): Promise<Result<Response, HttpError>> {
  return send(fetch_of(url, "DELETE"));
}

/// The response body as the exact text the server sent.
///
/// `Response.body` is the best-effort JSON parse of that text, and the parse is
/// lossy: a `text/plain` body of `42` becomes the number 42, one of `"hi"`
/// becomes the string `hi`, and an empty body becomes `null`. This returns
/// `Result` rather than `string` because the failing case is coming, not
/// because it exists yet: today every response carries its bytes, so the
/// answer is always `Ok`. Whether a non-text `content-type` should be `Err` is
/// an open call recorded against G118 in the gap ledger.
export function to_text(response: Response): Result<string, string> {
  return Ok(response.raw);
}

async function request(
  url: string,
  method: string,
  body: unknown,
  bounds: { timeout_ms: number; redirect: RedirectPolicy; max_body_bytes: number },
): Promise<Result<Response, HttpError>> {
  // A deadline the host's timer cannot hold. `setTimeout` clamps anything past
  // 2^31-1 to one millisecond instead of refusing it, so without this check a
  // 35-day bound aborted the request in 1ms and reported the 35 days as
  // elapsed. It is the caller's argument that is wrong, so the kind says so.
  if (bounds.timeout_ms > MAX_TIMEOUT_MS) {
    return Err({
      status: 0,
      message: `a request deadline must be at most ${String(MAX_TIMEOUT_MS)}ms, got ${String(bounds.timeout_ms)}`,
      kind: "argument",
    });
  }
  const limit = bounds.max_body_bytes;
  if (!Number.isSafeInteger(limit) || limit < 1) {
    return Err({
      status: 0,
      message: `max_body_bytes must be a whole number of at least 1, got ${String(limit)}`,
      kind: "argument",
    });
  }
  // An `AbortController` cancels the request itself. Racing a timer against the
  // promise would resolve the caller while the request stayed in flight.
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (bounds.timeout_ms > 0) {
    timer = setTimeout(() => controller.abort(), bounds.timeout_ms);
  }
  try {
    const init: RequestInit = {
      method,
      redirect: bounds.redirect,
      signal: controller.signal,
    };
    if (body !== undefined) {
      init.body = JSON.stringify(body);
      init.headers = { "content-type": "application/json" };
    }
    const res = await fetch(url, init);
    // A browser answers a `manual` redirect with an opaque response: status 0,
    // no headers, no body. node hands back the 3xx itself, which the `!res.ok`
    // branch below returns. Passing the opaque one on as `Ok` would be a
    // response with status 0 that a caller cannot follow and cannot tell from
    // a real one.
    if (res.type === "opaqueredirect") {
      return Err({ status: 0, message: OPAQUE_REDIRECT_MESSAGE, kind: "status" });
    }
    const text = method === "HEAD" ? "" : await read_body(res, limit);
    if (text === null) {
      // Stopped at the limit, whatever the status: the caller sees the
      // response's own status and why the body is not here.
      return Err({
        status: res.status,
        message: `the response body from ${url} is longer than ${String(limit)} bytes; raise max_body_bytes to read it`,
        kind: "body_limit",
      });
    }
    const parsed: unknown = text === "" ? null : parse_body(text);
    const raw = text;
    const headers: Record<string, string> = {};
    res.headers.forEach((value, key) => {
      headers[key.toLowerCase()] = value;
    });
    if (!res.ok) {
      // A `manual` redirect lands here (3xx is not ok), and the caller asked to
      // see it, so hand back the response rather than an error.
      if (bounds.redirect === "manual" && res.status >= 300 && res.status < 400) {
        return Ok({ status: res.status, headers, body: parsed, raw, url: res.url });
      }
      return Err({ status: res.status, message: text, kind: "status" });
    }
    return Ok({ status: res.status, headers, body: parsed, raw, url: res.url });
  } catch (e: unknown) {
    if (controller.signal.aborted) {
      return Err({
        status: 0,
        message: `request to ${url} exceeded ${bounds.timeout_ms}ms and was aborted`,
        kind: "timeout",
      });
    }
    const message = (e as { message?: string } | null)?.message ?? String(e);
    return Err({ status: 0, message, kind: "network" });
  } finally {
    if (timer !== undefined) {
      clearTimeout(timer);
    }
  }
}

/// The body as text, or `null` once it is longer than `limit` bytes. A
/// `content-length` over the limit stops the read before a byte arrives, and a
/// body without one, or one that lies, stops as soon as the bytes read pass the
/// limit, so nothing past it is held. The bytes are decoded as UTF-8 the way
/// the host's `text()` decodes them.
async function read_body(res: globalThis.Response, limit: number): Promise<string | null> {
  const declared = Number(res.headers.get("content-length") ?? "");
  const stream = res.body;
  if (Number.isFinite(declared) && declared > limit) {
    await stream?.cancel().catch(() => {});
    return null;
  }
  if (stream === null) {
    return "";
  }
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > limit) {
      await reader.cancel().catch(() => {});
      return null;
    }
    chunks.push(value);
  }
  const all = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.byteLength;
  }
  return new TextDecoder("utf-8").decode(all);
}

function parse_body(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}
