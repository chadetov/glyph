// std/http — a small HTTP server, plus the client `std/fetch` owns.
//
// Client calls are async and return a `Result`; a Glyph caller `await`s them. A
// thrown fetch or a non-2xx status becomes `Err(HttpError)`. They are
// `std/fetch`'s, called through this module so existing programs keep working;
// new code, and every module a browser loads, imports `std/fetch` directly,
// because this one loads `node:http`.
//
// The server (`listen`) is errors-as-values too: a `Handler` returns
// `Result<Response, string>` — `Ok(response)` is written with the handler's
// status (a 404 is a normal `Ok`), and `Err(message)` becomes a 500 carrying
// that message. An exception that escapes the handler becomes a 500 that says
// only `internal server error`, and is printed on stderr: its text was written
// for the program's author, not for the client.
//
// `listen` resolves when the socket is **bound**, handing back a
// `net.Server`, because node's HTTP server is a TCP server: stop it with
// `net.stop`, and `net.on_stop` says when it stopped. The process stays alive
// while a listener is pending, so a server nobody stops runs for the life of
// the program with nothing awaiting it.
//
// A `Response` carries its headers, so the server is not limited to a JSON API:
// `html` serves a page, `redirect` sets a `location`, and `with_header` adds
// anything else. The content type is inferred from the body only when the
// response does not already name one.

import { type Result, Err } from "./result";
import { type Server, type ServerError, adopt, type HostListenable } from "./net";
import { type Option, Some, None } from "./option";
import { type Html } from "./html";
import * as F from "./fetch";
import {
  createServer,
  validateHeaderName,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";

export type Request = {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: unknown;
  // The unparsed request body, decoded as UTF-8. `body` is `parse_body(raw)`;
  // `raw` is what a signature (HMAC) over a text payload is verified against:
  // encoding it again gives the bytes the client sent. A body that is not UTF-8
  // does not survive the decoding, because each invalid byte sequence becomes
  // U+FFFD. Empty string when there is no body.
  raw: string;
};

// The client half lives in `std/fetch` (D96), which imports nothing from node
// and so loads in a page. These five types are second names for its
// declarations, so a value moves between the two modules with no conversion and
// `match e.kind` is the same union under either spelling. The client functions
// below call the one implementation there; `std/http` keeps them so no program
// written against it breaks.

/// An HTTP response, on both halves of the module: what a handler returns and
/// what a client call resolves to. The declaration is `std/fetch`'s.
export type Response = F.Response;

/// Why a request failed. The declaration is `std/fetch`'s.
export type HttpErrorKind = F.HttpErrorKind;

export type HttpError = F.HttpError;

/// What to do with a 3xx. The declaration is `std/fetch`'s.
export type RedirectPolicy = F.RedirectPolicy;

/// One request, spelled out. The declaration is `std/fetch`'s.
export type Fetch = F.Fetch;

/// A `Fetch` with the defaults every verb uses. `std/fetch`'s `fetch_of`.
export function fetch_of(url: string, method: string): Fetch {
  return F.fetch_of(url, method);
}

/// Issue a request under the bounds it carries. `std/fetch`'s `send`.
export async function send(f: Fetch): Promise<Result<Response, HttpError>> {
  return F.send(f);
}

/// A HEAD request: the status and headers with no body fetched.
export async function head(url: string): Promise<Result<Response, HttpError>> {
  return F.head(url);
}

export async function get(url: string): Promise<Result<Response, HttpError>> {
  return F.get(url);
}

export async function post(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return F.post(url, body);
}

export async function put(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return F.put(url, body);
}

export async function patch(url: string, body: unknown): Promise<Result<Response, HttpError>> {
  return F.patch(url, body);
}

// `del`, not `delete`: `delete` is a reserved word and cannot be an import name.
export async function del(url: string): Promise<Result<Response, HttpError>> {
  return F.del(url);
}

/// The response body as the exact text the server sent. `std/fetch`'s
/// `to_text`.
export function to_text(response: Response): Result<string, string> {
  return F.to_text(response);
}

/// Build an `application/json` response.
export function json(status: number, body: unknown): Response {
  return {
    status,
    headers: { "content-type": "application/json" },
    body,
    raw: JSON.stringify(body),
    url: "",
  };
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// A request handler. May be sync or async; returns `Ok(response)` for any
/// status (a 404 is a normal `Ok`) or `Err(message)` to send a 500 whose body is
/// `{"error": message}`. A handler that throws sends a 500 without the
/// exception's text, which goes to stderr.
export type Handler = (
  req: Request,
) => Result<Response, string> | Promise<Result<Response, string>>;

/// Build a `text/plain` response.
export function text(status: number, body: string): Response {
  return {
    status,
    headers: { "content-type": "text/plain; charset=utf-8" },
    body,
    raw: body,
    url: "",
  };
}

/// Build a `text/html` response, so a browser renders the markup instead of
/// showing it as source.
export function html(status: number, body: Html): Response {
  // An `Html` holds its markup under one field; `std/html` builds it.
  const page = (body as unknown as { readonly markup: string }).markup;
  return {
    status,
    headers: { "content-type": "text/html; charset=utf-8" },
    body: page,
    raw: page,
    url: "",
  };
}

/// Build a redirect: the given status (302, 301, 303, 307, 308) and a
/// `location` header pointing at `location`. The body is empty.
export function redirect(status: number, location: string): Response {
  return { status, headers: { location }, body: "", raw: "", url: "" };
}

/// A copy of `resp` with one more header set (replacing any header of the same
/// name, compared case-insensitively). Returns a new `Response` rather than
/// mutating: Glyph has no record-field mutation, so the copy is the honest
/// shape. `http.with_header(http.html(200, page), "cache-control", "no-store")`.
export function with_header(resp: Response, name: string, value: string): Response {
  const headers: Record<string, string> = {};
  const lower = name.toLowerCase();
  for (const [key, existing] of Object.entries(resp.headers)) {
    if (key.toLowerCase() !== lower) {
      headers[key] = existing;
    }
  }
  headers[name] = value;
  return { status: resp.status, headers, body: resp.body, raw: resp.raw, url: resp.url };
}

/// The URL query string parsed into a record (`/x?a=1&b=2` -> `{ a: "1", b: "2" }`).
export function query(req: Request): Record<string, string> {
  const out: Record<string, string> = {};
  const q = req.url.indexOf("?");
  if (q < 0) {
    return out;
  }
  // `forEach`, not `for...of`: iterating a `URLSearchParams` needs
  // `dom.iterable` on TypeScript before 6, which a project without
  // `@types/node` does not have. Same order, and a repeated key keeps the
  // last value.
  new URLSearchParams(req.url.slice(q + 1)).forEach((value, key) => {
    out[key] = value;
  });
  return out;
}

/// The URL path, without the query string.
export function path(req: Request): string {
  const q = req.url.indexOf("?");
  return q < 0 ? req.url : req.url.slice(0, q);
}

/// The unparsed request body as text (empty string when there is no body).
/// `req.body` is the parsed value; `raw` is the text it was parsed from, which
/// is what a signature check (HMAC over the payload) must run over, since
/// re-serializing a parsed body changes whitespace and key order. The text is
/// decoded as UTF-8, so for a body in another encoding it is not what was sent.
export function raw(req: Request): string {
  return req.raw;
}

/// An `application/x-www-form-urlencoded` request body parsed into a record
/// (`a=1&b=hello+world` -> `{ a: "1", b: "hello world" }`). Decodes `+` as a
/// space and percent-escapes as their bytes. A key repeated in the body keeps
/// the last value. Reads `req.raw`, so it is independent of `req.body`: a
/// program that wants the raw text or a JSON body still gets them unchanged.
export function form(req: Request): Record<string, string> {
  const out: Record<string, string> = {};
  // `forEach` for the reason `query` gives.
  new URLSearchParams(req.raw).forEach((value, key) => {
    out[key] = value;
  });
  return out;
}

/// The request path split into its non-empty segments: `/tasks/5` becomes
/// `["tasks", "5"]`. Designed for routing with array patterns, e.g.
/// `match segments(req) { ["tasks", id] => ... }`.
export function segments(req: Request): Array<string> {
  return path(req)
    .split("/")
    .filter((s) => s.length > 0);
}

/// A request header by name (case-insensitive), or `None` if it is absent.
/// Untrusted input is an `Option`, so a missing header cannot be mistaken for a
/// present one — you must handle the `None` case.
export function header(req: Request, name: string): Option<string> {
  const value = req.headers[name.toLowerCase()];
  return value === undefined ? None : Some(value);
}

/// A single URL query parameter by name, or `None` if it is absent.
export function query_param(req: Request, name: string): Option<string> {
  const q = req.url.indexOf("?");
  if (q < 0) {
    return None;
  }
  const value = new URLSearchParams(req.url.slice(q + 1)).get(name);
  return value === null ? None : Some(value);
}

/// Start an HTTP server on `port`, dispatching each request to `handler`.
/// Resolves `Ok(void)` when the server closes, `Err(message)` on a bind failure.
/// Stays pending while listening, so `await http.serve(...)` keeps `main` (and
/// the process) alive.
/**
 * Start serving on `host:port`, and hand back the server.
 *
 * The same contract as `net.listen`, and the same `Server`, because node's HTTP
 * server *is* a TCP server: `Ok` means the port is bound, `Err` says why it is
 * not, `net.stop` ends it and `net.on_stop` says when it ended.
 *
 * This replaced a `serve` that resolved only when the server closed, with
 * nothing able to close one. Its `Ok` branch could never run, and because a
 * `match` on a `Result` must be exhaustive, every caller was forced to write an
 * arm that could not execute. Worse, a failure *after* a successful bind
 * resolved that promise with `Err` while the server was still listening and
 * still answering requests, so the value said dead and the process said alive.
 */
export function listen(
  host: string,
  port: number,
  handler: Handler,
): Promise<Result<Server, ServerError>> {
  const server = createServer((nreq, nres) => {
    void respond(nreq, nres, handler);
  });
  return adopt(server as unknown as HostListenable, host, port);
}

async function respond(
  nreq: IncomingMessage,
  nres: ServerResponse,
  handler: Handler,
): Promise<void> {
  const outcome = await read_request(nreq);
  if (outcome.tag === "gone") {
    // The client left before finishing its body. There is nothing to answer,
    // and writing to a dead socket is how a server takes itself down.
    return;
  }
  if (outcome.tag === "too_large") {
    nres.writeHead(413, { "content-type": "text/plain; charset=utf-8" });
    nres.end("request body too large");
    return;
  }
  const req = outcome.request;
  let result: Result<Response, string>;
  try {
    result = await handler(req);
  } catch (e: unknown) {
    // The handler chose no message here, so none is sent: a rejected `fetch` or
    // a driver's error names hosts, paths and queries. The path is logged
    // without its query string, which can carry a token, and as an argument:
    // in the format string, `%d0` from an encoded path would consume `e`.
    console.error("std/http: the handler for %s %s threw:", req.method, path(req), e);
    result = Err("internal server error");
  }
  try {
    write_response(
      nres,
      result.tag === "Ok" ? result.value : json(500, { error: result.value }),
    );
  } catch (e: unknown) {
    // The handler answered with something no HTTP response can carry: a status
    // of 0 (what `HttpError.status` holds when no answer came), a header name
    // with a space in it, a body JSON cannot encode. Nothing awaits `respond`,
    // so a throw that leaves it takes the process down.
    console.error("std/http: the response to %s %s could not be sent:", req.method, path(req), e);
    if (nres.headersSent) {
      nres.destroy();
      return;
    }
    // The failed attempt may have left its own length and connection state
    // behind, so both are stated here.
    const body = JSON.stringify({ error: "internal server error" });
    nres.writeHead(500, {
      "content-type": "application/json",
      "content-length": String(body.length),
      connection: "close",
    });
    nres.end(body);
  }
}

/// Put one response on the wire. Everything that can throw comes before
/// `writeHead` takes effect, so the caller can still send a 500 instead.
function write_response(nres: ServerResponse, resp: Response): void {
  const unforwarded = resp.url === "" ? [] : unforwarded_headers(resp.headers);
  const headers: Record<string, string> = {};
  for (const [key, value] of Object.entries(resp.headers)) {
    if (unforwarded.includes(key.toLowerCase())) continue;
    // `writeHead` checks the name too, but only after a 204 or a 304 has
    // switched the body off, which the 500 sent in its place would inherit.
    validateHeaderName(key);
    headers[key] = sanitize_header_value(value);
  }
  // The content type is inferred (string body -> text/plain, anything else ->
  // JSON) only when the response does not already carry one, so a response
  // built by `json`/`text`/`html` keeps exactly the type it declared.
  const declared = Object.keys(headers).find((key) => key.toLowerCase() === "content-type");
  const payload = payload_of(resp, declared !== undefined && /json/i.test(headers[declared] ?? ""));
  if (declared === undefined) {
    const is_text = typeof resp.body === "string" || payload === "";
    headers["content-type"] = is_text ? "text/plain; charset=utf-8" : "application/json";
  }
  nres.writeHead(resp.status, headers);
  nres.end(payload);
}

/// The text to send for a response.
///
/// `body` alone cannot say: `json(200, "hi")` and `text(200, "hi")` hold the
/// same string, and only `raw` knows that the first is `"hi"` with its quotes.
/// So `raw` is sent where it is known to spell `body`. Where the two disagree
/// the handler changed or built the record itself, and `body` is what it meant.
///
/// `text(200, encoded)` relabelled as JSON has `raw` equal to `body` and goes
/// out as it is, so JSON a program encoded itself is not encoded twice.
function payload_of(resp: Response, declares_json: boolean): string {
  const { body, raw } = resp;
  if (typeof body === "string" && raw === body) return body;
  const encoded = JSON.stringify(body);
  if (resp.url !== "") {
    // A fetched response. `std/fetch` reads an empty body as `null`, and
    // `parse_body` is how it read any other, so a body nobody touched goes out
    // as the text that came in: its whitespace, and digits a number would lose.
    if (raw === "" && body === null) return "";
    if (JSON.stringify(parse_body(raw)) === encoded) return raw;
  } else if (declares_json && raw === encoded) {
    return raw;
  }
  return typeof body === "string" ? body : encoded;
}

/// The headers of a fetched response that describe the connection it came over
/// or the bytes it had on it, in lower case. `fetch` has already joined and
/// decompressed the body, so the old length and encoding are wrong for the text
/// sent here: the client would wait for bytes that never come, or try to
/// decompress plain text.
function unforwarded_headers(headers: Record<string, string>): string[] {
  const names = [
    "content-length",
    "content-encoding",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
  ];
  for (const [key, value] of Object.entries(headers)) {
    // `connection` also names any other header meant for one hop only.
    if (key.toLowerCase() === "connection") {
      names.push(...value.split(",").map((name) => name.trim().toLowerCase()));
    }
  }
  return names;
}

/// Drop every character Node refuses to write in a header value, keeping tab
/// and the printable Latin-1 range. CR and LF are the dangerous case: a newline
/// in a header is response splitting, and an attacker-controlled value (a
/// `location` built from a query parameter, say) could otherwise inject headers
/// or a second response. Anything above U+00FF is rejected too, so a redirect to
/// a URL containing an emoji would throw. Node's check is
/// `/[^\t\x20-\x7e\x80-\xff]/`, and it throws `ERR_INVALID_CHAR` from
/// `writeHead`, where `respond` has no `Result` to put the error in and could
/// only answer 500. The characters are removed instead, so no header value the
/// server writes can ever be one Node rejects.
function sanitize_header_value(value: string): string {
  return value.replace(/[^\t\x20-\x7e\x80-\xff]/g, "");
}

/**
 * The largest request body this server will hold in memory.
 *
 * There was no limit, which made an unauthenticated client able to exhaust the
 * process's memory by POSTing forever. Eight megabytes is far above what an API
 * request carries, including a base64 payload, and far below what a stream
 * would need. It is not configurable because a program that genuinely needs
 * more wants a streaming read rather than a bigger buffer, and Glyph has no
 * streaming read yet (G105); when that lands, this becomes part of its design
 * rather than a constant.
 */
const MAX_BODY_BYTES = 8 * 1024 * 1024;

/**
 * What reading a request produced.
 *
 * `gone` is the case that used to hang: a client that disconnects mid-body
 * never fires `end`, so a read waiting only for `end` never settles, `respond`
 * never returns, and the request's whole closure is retained for the life of
 * the process. One interrupted upload in a loop was a memory leak with nothing
 * in the log.
 */
type ReadOutcome =
  | { tag: "request"; request: Request }
  | { tag: "too_large" }
  | { tag: "gone" };

function read_request(nreq: IncomingMessage): Promise<ReadOutcome> {
  return new Promise((resolve) => {
    nreq.setEncoding("utf8");
    let raw = "";
    let size = 0;
    let settled = false;
    const settle = (outcome: ReadOutcome): void => {
      if (settled) return;
      settled = true;
      resolve(outcome);
    };
    nreq.on("data", (chunk) => {
      if (settled) return;
      // Bytes, not characters: `chunk.length` counts UTF-16 code units, so a
      // body of three-byte characters would be allowed to reach three times the
      // limit before this noticed.
      size += Buffer.byteLength(chunk);
      if (size > MAX_BODY_BYTES) {
        settle({ tag: "too_large" });
        return;
      }
      raw += chunk;
    });
    nreq.on("end", () => {
      const headers: Record<string, string> = {};
      for (const [key, value] of Object.entries(nreq.headers)) {
        if (typeof value === "string") {
          headers[key] = value;
        }
      }
      settle({
        tag: "request",
        request: {
          url: nreq.url ?? "",
          method: nreq.method ?? "GET",
          headers,
          body: raw === "" ? null : parse_body(raw),
          raw,
        },
      });
    });
    // Both of these mean there is no request and no one to answer.
    nreq.on("aborted", () => settle({ tag: "gone" }));
    nreq.on("error", () => settle({ tag: "gone" }));
  });
}

function parse_body(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}
