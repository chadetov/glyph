// std/websocket — a WebSocket client.
//
// The host's `WebSocket` is a global class, and Glyph resolves imported module
// names rather than ambient globals, so before this module a Glyph program
// could not name it at all: not the constructor (`new WebSocket(url)` is
// E0103), not the type, and not the fields of the events it delivers. A Discord
// gateway client written against it needed six separate escapes to raw
// TypeScript, which is six places where the type checker stopped helping.
//
// The shape here is deliberately not a mirror of the browser API. `addEventListener`
// with an event-name string and an event object whose useful field depends on
// which string you passed is a JavaScript idiom, and reproducing it would put
// every callback's parameter back into `unknown`. Instead each event is its own
// method taking exactly what that event carries: `on_message` gets the text,
// `on_close` gets the code and the reason. Nothing needs narrowing, and a typo
// in an event name is not possible because there are no event-name strings.
//
// Text and binary frames are delivered separately. `on_message` gets text,
// `on_binary` gets `Bytes`, and a frame goes to exactly one of them. Until
// 0.1.80 there was no byte type, so a binary frame was decoded as UTF-8 and
// handed to `on_message`, which is fine for a JSON protocol and silently
// corrupts anything else.
//
// Unlike TCP, a WebSocket frame carries its own boundaries, so a message
// arrives whole and there is none of the partial-character handling `std/net`
// needs. The split here is by payload kind, not by chunking.

import { type Result, Ok, Err } from "./result";
import { type Bytes } from "./bytes";

/** A connection. Created by `connect`. */
export type Socket = {
  readonly __socket: unique symbol;
};

/** The minimum of the host global this module uses. */
type HostSocket = {
  send(data: string | Uint8Array): void;
  binaryType: string;
  protocol: string;
  close(code?: number, reason?: string): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
  readyState: number;
};

type HostSocketCtor = new (url: string, protocols?: string | string[]) => HostSocket;

function host(): HostSocketCtor {
  const ctor = (globalThis as { WebSocket?: HostSocketCtor }).WebSocket;
  if (typeof ctor !== "function") {
    throw new Error(
      "std/websocket: this runtime has no WebSocket. Node 22+ provides one; " +
        "on an older Node, run with --experimental-websocket.",
    );
  }
  return ctor;
}

/**
 * Open a connection to `url` (`ws://` or `wss://`).
 *
 * Returns immediately; the connection is not open yet. Register the handlers
 * you want first, and write in `on_open`. A send before the socket is open is
 * dropped rather than throwing, so a race during startup does not crash the
 * program.
 */
export function connect(url: string): Socket {
  const Ctor = host();
  const s = new Ctor(url);
  // Ask for octets rather than a Blob, so `on_binary` has something it can
  // hand over without an async read. The default differs between runtimes,
  // which is exactly the kind of thing a program should not have to know.
  s.binaryType = "arraybuffer";
  watch_dial(s);
  return s as unknown as Socket;
}

/**
 * Open a connection, offering one or more subprotocols.
 *
 * The server picks one and `protocol` reports which, or the empty string if it
 * declined them all. A server that recognizes none of them closes the
 * connection, so the choice is worth reading before sending anything that
 * depends on it.
 */
export function connect_with(url: string, protocols: ReadonlyArray<string>): Socket {
  const Ctor = host();
  const s = new Ctor(url, protocols as string[]);
  s.binaryType = "arraybuffer";
  watch_dial(s);
  return s as unknown as Socket;
}

/** The close of a client connection, delivered once to every `on_close`. */
type DialState = { closed: boolean; handlers: Array<(code: number, reason: string) => void> };

const dials = new WeakMap<object, DialState>();

/**
 * Deliver a client connection's close exactly once, and deliver one for a
 * dial that fails before it opens.
 *
 * Node 22's `WebSocket` fires `error` and never `close` for a dial that
 * fails before the handshake completes (a refused port, a server that picks
 * none of the offered subprotocols), and stays CONNECTING. The reference
 * promises a close with 1006 after every error, so a dial still CONNECTING
 * once the error has been handled is closed with 1006 here (G939). A real
 * close that arrives as well is not delivered a second time.
 */
function watch_dial(s: HostSocket): void {
  const state: DialState = { closed: false, handlers: [] };
  dials.set(s, state);
  const deliver = (code: number, reason: string): void => {
    if (state.closed) return;
    state.closed = true;
    for (const handler of state.handlers) handler(code, reason);
  };
  s.addEventListener("close", (event: unknown) => {
    const e = event as { code?: number; reason?: string };
    deliver(typeof e.code === "number" ? e.code : 1006, e.reason || "");
  });
  s.addEventListener("error", () => {
    // 0 is CONNECTING.
    setTimeout(() => {
      if (s.readyState === 0) deliver(1006, "");
    }, 0);
  });
}

/** The subprotocol the server accepted, or `""` if it accepted none. */
export function protocol(socket: Socket): string {
  return raw(socket).protocol;
}

function raw(socket: Socket): HostSocket {
  return socket as unknown as HostSocket;
}

/** Called once, when the connection is established. */
export function on_open(socket: Socket, handler: () => void): void {
  raw(socket).addEventListener("open", () => handler());
}

/**
 * Called for each **text** frame, with its text.
 *
 * A binary frame does not reach this handler; register `on_binary` for those.
 * Before 0.1.80 a binary frame was decoded as UTF-8 and delivered here, which
 * was right for a JSON protocol and wrong for everything else.
 */
export function on_message(socket: Socket, handler: (text: string) => void): void {
  raw(socket).addEventListener("message", (event: unknown) => {
    const data = (event as { data?: unknown }).data;
    if (typeof data === "string") handler(data);
  });
}

/**
 * Called for each **binary** frame, with its octets.
 *
 * The frame is delivered whole: WebSocket carries message boundaries, so unlike
 * a TCP read this is never half of anything.
 */
export function on_binary(socket: Socket, handler: (data: Bytes) => void): void {
  raw(socket).addEventListener("message", (event: unknown) => {
    const data = (event as { data?: unknown }).data;
    const bytes = octets_of(data);
    if (bytes !== null) handler(bytes);
  });
}

/**
 * Called once, when the connection closes, with the close code and reason.
 *
 * The code is what distinguishes an outage worth retrying from a rejection that
 * will be rejected identically forever, so it is handed over rather than
 * summarized. It is the code the other end sent, or 1005 when its close carried
 * none. A connection that ended without a close, or failed before it opened,
 * reports 1006 ("abnormal closure").
 */
export function on_close(
  socket: Socket,
  handler: (code: number, reason: string) => void,
): void {
  const dial = dials.get(raw(socket));
  if (dial !== undefined) {
    dial.handlers.push(handler);
    return;
  }
  raw(socket).addEventListener("close", (event: unknown) => {
    const e = event as { code?: number; reason?: string };
    handler(typeof e.code === "number" ? e.code : 1006, e.reason || "");
  });
}

/**
 * Called when the connection errors.
 *
 * A close always follows, so this is for reporting; the decision about what to
 * do next belongs in `on_close`, which knows the code.
 */
export function on_error(socket: Socket, handler: () => void): void {
  raw(socket).addEventListener("error", () => handler());
}

/**
 * Send a text frame.
 *
 * Returns whether it was sent. A socket that is not open yet, or is already
 * closing, reports `false` instead of throwing: a program that writes into a
 * connection the network has just dropped should get a value it can act on, not
 * an exception on a callback stack it does not control.
 */
export function send(socket: Socket, text: string): boolean {
  const s = raw(socket);
  // 1 is OPEN in every WebSocket implementation.
  if (s.readyState !== 1) {
    return false;
  }
  s.send(text);
  return true;
}

/**
 * Send a binary frame.
 *
 * Same contract as `send`: `false` rather than a throw when the socket is not
 * open. The peer receives it as a binary frame, so it arrives at the other
 * end's `on_binary` and not its `on_message`.
 */
export function send_bytes(socket: Socket, data: Bytes): boolean {
  const s = raw(socket);
  if (s.readyState !== 1) {
    return false;
  }
  s.send(data);
  return true;
}

/**
 * Close the connection, sending `code` and `reason` to the other end.
 *
 * `code` is 1000 ("normal closure") when left out, so one `close` call means
 * the same at either end (G954): a client's close used to send no code, and
 * the server's `on_close` read 1005. It must be 1000 or an application code
 * from 3000 to 4999, the host's own rule for a client close, and `reason` at
 * most 123 bytes of UTF-8, which is what fits a close frame. Anything else
 * throws a `RangeError` before a frame is sent, as `listen` refuses a bad
 * option before it binds.
 *
 * `on_close` still fires. Closing an already-closed socket does nothing, so
 * teardown paths are safe to run more than once.
 */
export function close(socket: Socket, code?: number, reason?: string): void {
  const status = code ?? 1000;
  const text = reason ?? "";
  if (!Number.isInteger(status) || !(status === 1000 || (status >= 3000 && status <= 4999))) {
    throw new RangeError(`websocket.close: the code must be 1000 or from 3000 to 4999, got ${String(status)}`);
  }
  const size = encode_utf8(text).length;
  if (size > MAX_CLOSE_REASON_BYTES) {
    throw new RangeError(
      `websocket.close: the reason must be at most ${String(MAX_CLOSE_REASON_BYTES)} bytes, got ${String(size)}`,
    );
  }
  const s = raw(socket);
  // 2 is CLOSING, 3 is CLOSED.
  if (s.readyState === 2 || s.readyState === 3) {
    return;
  }
  s.close(status, text);
}

/**
 * The longest close reason, in bytes: a close frame's payload is at most 125
 * bytes (RFC 6455 §5.5), and the code takes two of them.
 */
const MAX_CLOSE_REASON_BYTES = 123;

/** Whether the connection is open and can carry a frame right now. */
export function is_open(socket: Socket): boolean {
  return raw(socket).readyState === 1;
}

// The octets of a binary frame, or `null` when the frame was text. Runtimes
// differ on what they hand over (an `ArrayBuffer` after `binaryType` is set, a
// `Buffer` on some Node builds), so both are accepted; the view is over the
// same memory rather than a copy.
function octets_of(data: unknown): Bytes | null {
  if (typeof data === "string") {
    return null;
  }
  if (data instanceof ArrayBuffer) {
    return new Uint8Array(data);
  }
  if (ArrayBuffer.isView(data)) {
    const v = data as ArrayBufferView;
    return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  }
  return null;
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------
//
// A server-side connection is the same `Socket` as a client one. It has to be:
// otherwise `on_message`, `send`, `send_bytes`, `close` and `is_open` would each
// need a server-side twin, and every program handling both ends would carry two
// vocabularies for one idea. So the frame codec below presents exactly the shape
// the client functions already reach for (`send`, `close`, `addEventListener`,
// `readyState`, `protocol`), and everything above this line works unchanged on
// either end.
//
// RFC 6455 in the parts that matter: the handshake proves the peer is a
// WebSocket client rather than something that wandered onto the port, frames
// from a client are always masked, a message can be split across a first frame
// and continuations, and control frames (ping/close) can arrive in the middle of
// a fragmented message and must be answered without disturbing it.

import { createHash } from "node:crypto";
import * as net from "./net";

/** A listening WebSocket server, from `listen`. Stop it with `stop`. */
export type Server = {
  readonly __ws_server: unique symbol;
};

// The constant every WebSocket handshake concatenates, from RFC 6455 §1.3. It
// exists so a server cannot accidentally accept a plain HTTP request.
const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const OPCODE_CONTINUATION = 0x0;
const OPCODE_TEXT = 0x1;
const OPCODE_BINARY = 0x2;
const OPCODE_CLOSE = 0x8;
const OPCODE_PING = 0x9;
const OPCODE_PONG = 0xa;

/**
 * The largest message this server holds in memory, in one frame or put
 * together from fragments, unless `listen` is given another.
 *
 * The same eight megabytes `std/http` allows a request body, and for the same
 * reason: a frame says how long it is before it arrives, and without a limit
 * one client could have the server collect until the process ran out of memory.
 */
const MAX_MESSAGE_BYTES = 8 * 1024 * 1024;

/** The largest handshake request, which is what node allows an HTTP header. */
const MAX_HANDSHAKE_BYTES = 16 * 1024;

/**
 * How long a connection has to finish its handshake, unless `listen` is given
 * another: ten seconds from the moment it is accepted (G951). A client that
 * connects and sends nothing, or sends a request a byte at a time, would
 * otherwise hold a socket and its buffer for as long as it liked.
 */
const HANDSHAKE_TIMEOUT_MS = 10_000;

/** The longest delay `setTimeout` holds without clamping it to 1 ms. */
const MAX_TIMEOUT_MS = 2_147_483_647;

/** What a connection that did not finish its handshake in time is answered. */
const HANDSHAKE_TIMEOUT_ANSWER = "HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n";

type Listener = (event: unknown) => void;

/**
 * Accept WebSocket connections on `host:port`.
 *
 * The same contract as `net.listen`, including the explicit host: `Ok` means the
 * port is bound, `Err` says why it is not. Each accepted connection is an
 * ordinary `Socket`, so the handler uses `on_message`, `on_binary`, `send` and
 * `close` exactly as a client does.
 *
 * `options.max_message_bytes` sets the largest message a connection may hold,
 * 8 MiB when left out. It must be a whole number of at least 1; anything else
 * throws a `RangeError` before the port is bound.
 *
 * `options.handshake_timeout_ms` is how long an accepted connection has to
 * finish its handshake, 10 000 when left out. One that has not is answered
 * `HTTP/1.1 408 Request Timeout` with `Connection: close` and closed; no
 * `Socket` was handed out, so no `on_close` runs. `options.idle_timeout_ms`,
 * off when left out, closes a connection that has received nothing for that
 * long with code 1000 and the reason `idle for <n> ms`, which its `on_close`
 * reports. Each must be a whole number from 1 to 2 147 483 647 (the most a
 * timer holds); anything else throws a `RangeError` before the port is bound.
 */
export function listen(
  host: string,
  port: number,
  on_connection: (socket: Socket) => void,
  options?: { max_message_bytes?: number; handshake_timeout_ms?: number; idle_timeout_ms?: number },
): Promise<Result<Server, net.ServerError>> {
  const max_message = options?.max_message_bytes ?? MAX_MESSAGE_BYTES;
  if (!Number.isSafeInteger(max_message) || max_message < 1) {
    throw new RangeError(
      `websocket.listen: max_message_bytes must be a whole number of at least 1, got ${max_message}`,
    );
  }
  const handshake_ms = checked_timeout("handshake_timeout_ms", options?.handshake_timeout_ms ?? HANDSHAKE_TIMEOUT_MS);
  const idle = options?.idle_timeout_ms;
  const idle_ms = idle === undefined ? null : checked_timeout("idle_timeout_ms", idle);
  const limits: Limits = { max_message, handshake_ms, idle_ms };
  return net
    .listen(host, port, (conn: net.Socket) => {
      accept(conn, on_connection, limits);
    })
    .then((r) => (r.tag === "Ok" ? Ok(r.value as unknown as Server) : Err(r.value)));
}

/** What `listen` holds each connection to. `idle_ms` is `null` when off. */
type Limits = { max_message: number; handshake_ms: number; idle_ms: number | null };

// A timeout option: a whole number of milliseconds a timer can hold.
function checked_timeout(name: string, ms: number): number {
  if (!Number.isSafeInteger(ms) || ms < 1 || ms > MAX_TIMEOUT_MS) {
    throw new RangeError(
      `websocket.listen: ${name} must be a whole number from 1 to ${String(MAX_TIMEOUT_MS)}, got ${ms}`,
    );
  }
  return ms;
}

/**
 * Stop accepting. Open connections are left to finish, as in `net.stop`, and
 * stopping twice does nothing.
 */
export function stop(server: Server): void {
  net.stop(server as unknown as net.Server);
}

/** The port this server is listening on, which `listen(host, 0, ...)` picks. */
export function port(server: Server): number {
  return net.port(server as unknown as net.Server);
}

/** The server has stopped and its last connection has gone. */
export function on_stop(server: Server, handler: () => void): void {
  net.on_stop(server as unknown as net.Server, handler);
}

// One accepted TCP connection, from raw bytes to a `Socket`.
function accept(
  conn: net.Socket,
  on_connection: (socket: Socket) => void,
  limits: Limits,
): void {
  const max_message = limits.max_message;
  let handshaken = false;
  // Set once this end has refused the peer. What it still sends is dropped.
  let refused = false;
  const pending = byte_queue();
  const listeners: Record<string, Listener[]> = {};
  // A deadline from the moment of accepting, not a read timeout: a client that
  // sends its request a byte at a time is as stalled as one that sends nothing.
  let handshake_timer: ReturnType<typeof setTimeout> | undefined = setTimeout(() => {
    handshake_timer = undefined;
    if (!handshaken && !refused) refuse(HANDSHAKE_TIMEOUT_ANSWER);
  }, limits.handshake_ms);
  // Armed at the handshake and again whenever the peer sends anything.
  let idle_timer: ReturnType<typeof setTimeout> | undefined;
  function stop_timers(): void {
    if (handshake_timer !== undefined) clearTimeout(handshake_timer);
    if (idle_timer !== undefined) clearTimeout(idle_timer);
    handshake_timer = undefined;
    idle_timer = undefined;
  }
  function arm_idle(): void {
    const ms = limits.idle_ms;
    if (ms === null || closing) return;
    if (idle_timer !== undefined) clearTimeout(idle_timer);
    idle_timer = setTimeout(() => {
      idle_timer = undefined;
      if (closing || refused) return;
      // Recorded before the frame goes, so `on_close` reports why this end
      // closed whatever the peer answers.
      closed_with = { code: 1000, reason: `idle for ${String(ms)} ms` };
      closing = true;
      write_frame(conn, OPCODE_CLOSE, close_payload(closed_with.code, closed_with.reason));
      net.close(conn);
    }, ms);
  }
  // The frame codec is written against octets, so the handshake is read from
  // the same stream rather than from a text handler: a client is entitled to
  // put the first frame in the same packet as the request.
  net.on_data(conn, (chunk) => {
    if (refused) return;
    pending.append(chunk);
    if (handshaken) arm_idle();
    if (!handshaken) {
      const received = pending.bytes();
      // Only the new octets, and the three before them a split could have cut
      // the terminator at.
      const end = header_end(received, received.length - chunk.length);
      if (end > MAX_HANDSHAKE_BYTES || (end < 0 && received.length > MAX_HANDSHAKE_BYTES)) {
        refuse("HTTP/1.1 431 Request Header Fields Too Large\r\n\r\n");
        return;
      }
      if (end < 0) return;
      const request = latin1(received.subarray(0, end));
      pending.drop(end);
      const key = header_value(request, "sec-websocket-key");
      if (key === null) {
        refuse("HTTP/1.1 400 Bad Request\r\n\r\n");
        return;
      }
      const accept_key = createHash("sha1").update(key + GUID).digest("base64");
      net.send(
        conn,
        "HTTP/1.1 101 Switching Protocols\r\n" +
          "Upgrade: websocket\r\n" +
          "Connection: Upgrade\r\n" +
          `Sec-WebSocket-Accept: ${accept_key}\r\n\r\n`,
      );
      handshaken = true;
      if (handshake_timer !== undefined) clearTimeout(handshake_timer);
      handshake_timer = undefined;
      arm_idle();
      on_connection(socket);
      emit("open", {});
    }
    drain();
  });
  net.on_close(conn, () => {
    stop_timers();
    emit("close", closed_with ?? { code: 1006, reason: "" });
  });
  net.on_error(conn, () => emit("error", {}));

  let closing = false;
  // What the peer's close frame said, for `on_close`. Still `null` when the
  // connection goes means it ended without one.
  let closed_with: { code: number; reason: string } | null = null;
  // Whole messages only. A fragmented message accumulates here until its FIN,
  // so a handler never sees half of one, which is the guarantee that lets
  // `on_message` take a `string` rather than a chunk.
  let fragment_opcode = 0;
  const fragments = byte_queue();

  // Answer a handshake that will not become a connection.
  function refuse(answer: string): void {
    refused = true;
    stop_timers();
    pending.clear();
    net.send(conn, answer);
    net.close(conn);
  }

  // The rest of an oversized message is not read, so nothing after it can be
  // either: the frames have lost their place, and the connection ends here.
  function too_large(): void {
    refused = true;
    pending.clear();
    fragments.clear();
    if (!closing) {
      closing = true;
      // 1009 is "message too big" (RFC 6455 §7.4.1).
      write_frame(conn, OPCODE_CLOSE, close_payload(1009));
    }
    net.close(conn);
    emit("error", {});
  }

  function emit(type: string, event: unknown): void {
    for (const l of listeners[type] ?? []) l(event);
  }

  function drain(): void {
    for (;;) {
      const frame = parse_frame(pending.bytes(), fragments.bytes().length, max_message);
      if (frame === null) return;
      if (frame === "too_large") {
        too_large();
        return;
      }
      pending.drop(frame.size);
      const op = frame.opcode;
      if (op === OPCODE_CLOSE) {
        // Echo the close and let the TCP close deliver the event, with what
        // this frame said, so a handler can tell a peer that closed from one
        // that vanished.
        closed_with ??= read_close(frame.payload);
        if (!closing) {
          closing = true;
          // Echo the peer's own status back, which is what the RFC asks for,
          // and 1000 when it sent none.
          write_frame(
            conn,
            OPCODE_CLOSE,
            frame.payload.length >= 2 ? frame.payload : close_payload(1000),
          );
        }
        net.close(conn);
        return;
      }
      if (op === OPCODE_PING) {
        write_frame(conn, OPCODE_PONG, frame.payload);
        continue;
      }
      if (op === OPCODE_PONG) continue;
      if (op !== OPCODE_CONTINUATION) {
        fragment_opcode = op;
        fragments.clear();
      }
      fragments.append(frame.payload);
      if (!frame.fin) continue;
      const body = fragments.bytes();
      fragments.clear();
      emit("message", {
        data: fragment_opcode === OPCODE_TEXT ? utf8(body) : body,
      });
    }
  }

  // The object the client-side functions above already know how to drive.
  const socket = {
    get readyState(): number {
      // `writable` goes false when either end has hung up or the connection
      // has failed, with or without a close frame.
      if (closing || !writable(conn)) return 3;
      return handshaken ? 1 : 0;
    },
    protocol: "",
    binaryType: "arraybuffer",
    send(data: string | Uint8Array): void {
      if (typeof data === "string") {
        write_frame(conn, OPCODE_TEXT, encode_utf8(data));
      } else {
        write_frame(conn, OPCODE_BINARY, data);
      }
    },
    close(code: number, reason: string): void {
      if (closing) return;
      closing = true;
      // A close frame with no payload makes the peer report 1005, "no status
      // received", which is the code for a connection that ended without
      // saying why. This one was closed deliberately, so it carries the code
      // `close` was given (1000 when none was) and the peer's `on_close` can
      // tell the two apart.
      write_frame(conn, OPCODE_CLOSE, close_payload(code, reason));
      net.close(conn);
    },
    addEventListener(type: string, listener: Listener): void {
      (listeners[type] ??= []).push(listener);
    },
  } as unknown as Socket;
}

// --- framing ---------------------------------------------------------------

type Frame = { fin: boolean; opcode: number; payload: Uint8Array; size: number };

// `null` when the buffer does not hold a whole frame yet, which is the normal
// case on a stream: TCP splits wherever it likes. `"too_large"` as soon as the
// length says the message will not fit, before its payload is waited for;
// `fragmented` is how much of that message earlier frames already brought,
// and `max_message` the most the whole message may hold.
function parse_frame(
  b: Uint8Array,
  fragmented: number,
  max_message: number,
): Frame | "too_large" | null {
  if (b.length < 2) return null;
  const first = b[0] as number;
  const second = b[1] as number;
  const fin = (first & 0x80) !== 0;
  const opcode = first & 0x0f;
  const masked = (second & 0x80) !== 0;
  let len = second & 0x7f;
  let at = 2;
  if (len === 126) {
    if (b.length < at + 2) return null;
    len = ((b[at] as number) << 8) | (b[at + 1] as number);
    at += 2;
  } else if (len === 127) {
    if (b.length < at + 8) return null;
    // The high four octets would mean a payload past 4 GiB; reading them as
    // a float keeps the arithmetic honest rather than silently wrapping, and
    // the limit below compares the result whatever it is.
    let big = 0;
    for (let i = 0; i < 8; i++) big = big * 256 + (b[at + i] as number);
    len = big;
    at += 8;
  }
  // A control frame can arrive between two fragments and is no part of them.
  const before = opcode === OPCODE_CONTINUATION ? fragmented : 0;
  if (before + len > max_message) return "too_large";
  let mask: Uint8Array | null = null;
  if (masked) {
    if (b.length < at + 4) return null;
    mask = b.subarray(at, at + 4);
    at += 4;
  }
  if (b.length < at + len) return null;
  const raw = b.subarray(at, at + len);
  // A client MUST mask (RFC 6455 §5.1); unmasking in place would corrupt the
  // caller's buffer, so this copies.
  const payload = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    payload[i] = mask === null ? (raw[i] as number) : (raw[i] as number) ^ (mask[i & 3] as number);
  }
  return { fin, opcode, payload, size: at + len };
}

// Server frames are never masked (RFC 6455 §5.1).
function write_frame(conn: net.Socket, opcode: number, payload: Uint8Array): void {
  const len = payload.length;
  const head = len < 126 ? 2 : len < 65536 ? 4 : 10;
  const out = new Uint8Array(head + len);
  out[0] = 0x80 | opcode;
  if (len < 126) {
    out[1] = len;
  } else if (len < 65536) {
    out[1] = 126;
    out[2] = (len >> 8) & 0xff;
    out[3] = len & 0xff;
  } else {
    out[1] = 127;
    let rest = len;
    for (let i = 9; i >= 2; i--) {
      out[i] = rest & 0xff;
      rest = Math.floor(rest / 256);
    }
  }
  out.set(payload, head);
  net.send_bytes(conn, out as unknown as Bytes);
}

// --- small helpers ---------------------------------------------------------

// A close frame's status is two octets, big-endian, ahead of any reason text.
function close_payload(code: number, reason: string = ""): Uint8Array {
  const text = encode_utf8(reason);
  const out = new Uint8Array(2 + text.length);
  out[0] = (code >> 8) & 0xff;
  out[1] = code & 0xff;
  out.set(text, 2);
  return out;
}

type ByteQueue = {
  append(chunk: Uint8Array): void;
  // What is held, as a view. The octets in it are never written again.
  bytes(): Uint8Array;
  drop(count: number): void;
  clear(): void;
};

// Octets waiting for the rest of themselves. A new buffer is twice what it has
// to hold, so a message arriving in many packets is copied a constant number of
// times rather than once per packet.
function byte_queue(): ByteQueue {
  let buffer: Uint8Array = new Uint8Array(0);
  let start = 0;
  let end = 0;
  function clear(): void {
    buffer = new Uint8Array(0);
    start = 0;
    end = 0;
  }
  return {
    append(chunk) {
      if (start === end) {
        // Most packets hold whole frames, and those need no copy at all.
        buffer = chunk;
        start = 0;
        end = chunk.length;
        return;
      }
      if (end + chunk.length > buffer.length) {
        const held = buffer.subarray(start, end);
        buffer = new Uint8Array(2 * (held.length + chunk.length));
        buffer.set(held, 0);
        start = 0;
        end = held.length;
      }
      buffer.set(chunk, end);
      end += chunk.length;
    },
    bytes: () => buffer.subarray(start, end),
    drop(count) {
      start += count;
      // Empty again, so an idle connection holds on to nothing.
      if (start === end) clear();
    },
    clear,
  };
}

// The index after the blank line that ends a header, looking from `from`.
function header_end(b: Uint8Array, from: number): number {
  for (let i = Math.max(3, from); i < b.length; i++) {
    if (b[i - 3] === 13 && b[i - 2] === 10 && b[i - 1] === 13 && b[i] === 10) return i + 1;
  }
  return -1;
}

function header_value(request: string, name: string): string | null {
  for (const line of request.split("\r\n")) {
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    if (line.slice(0, colon).trim().toLowerCase() === name) {
      return line.slice(colon + 1).trim();
    }
  }
  return null;
}

function latin1(b: Uint8Array): string {
  return new TextDecoder("latin1").decode(b);
}

// The status and the reason a close frame carried. 1005 is the code reserved for
// "there was none" (RFC 6455 §7.1.5), which is what the host's client reports.
function read_close(payload: Uint8Array): { code: number; reason: string } {
  if (payload.length < 2) return { code: 1005, reason: "" };
  const code = ((payload[0] as number) << 8) | (payload[1] as number);
  return { code, reason: utf8(payload.subarray(2)) };
}

function writable(conn: net.Socket): boolean {
  return (conn as unknown as { writable: boolean }).writable;
}

function utf8(b: Uint8Array): string {
  return new TextDecoder("utf-8").decode(b);
}

function encode_utf8(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}
