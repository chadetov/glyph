//! What the modeled stdlib signatures accept, and how much of the stdlib they
//! cover.
//!
//! `tests/negative/stdlib_*.glyph` holds the refusals: each of those is a call
//! `tsc` rejects and `glyph check --no-tsc` used to pass. A refusal test on its
//! own says nothing about whether the signature is too narrow, so the first
//! test here is the other half: one program that calls every modeled function
//! the way it is meant to be called, which fails the moment a row is written
//! tighter than the runtime it describes.
//!
//! The second pins the coverage counts. They are the number this release's
//! work moves, and without a pin the next change to a table moves them
//! silently in either direction.

mod support;

use std::fs;

use glyph_cli::build::build_project_inner;

fn unique_tmp() -> support::Scratch {
    let dir = support::Scratch::new("glyph_stdlib_sig");
    fs::create_dir_all(dir.join("src")).expect("mkdir temp src");
    dir
}

/// Every modeled function, called correctly, in one module that must compile
/// clean through the Glyph stages.
///
/// The `--no-tsc` half is the point: a parameter type that is wrong in the
/// tightening direction shows up here and nowhere else, because `tsc` reads
/// the TypeScript and never sees the row.
#[test]
fn the_modeled_stdlib_signatures_accept_the_calls_they_describe() {
    let source = r#"module ok

import std/array
import std/bigint
import std/collections
import std/console
import std/dom
import std/fs
import std/io
import std/json
import std/math
import std/option
import std/path
import std/process
import std/record
import std/regex
import std/set
import std/storage
import std/store
import std/string
import std/time
import std/timers

fn is_short(s: string) -> bool {
  return string.len(s) < 4
}

fn shout(s: string) -> string {
  return string.upper(s)
}

fn width(s: string) -> number {
  return string.len(s)
}

fn transformed(o: Option<string>, xs: Array<string>) -> bool {
  let n = option.unwrap_or(option.map(o, width), 0)
  return array.all(xs, is_short) && n > 0
}

fn required(o: Option<string>) -> string {
  return match option.ok_or(o, "missing") {
    Ok(v) => v,
    Err(e) => e,
  }
}

type Point = {
  x: number,
}

fn decoded(body: string) -> number {
  let raw: Result<Point, Array<Issue>> = json.parse<Point>(body)
  let n = match raw {
    Ok(p) => p.x,
    Err(issues) => array.len(issues),
  }
  return match json.parse<Point>(body) {
    Ok(p) => p.x + n,
    Err(issues) => array.len(issues),
  }
}

fn files(dir: string) -> Array<string> {
  return match fs.read_dir(dir) {
    Ok(names) => names,
    Err(e) => [e.message],
  }
}

fn read(p: string) -> string {
  return match fs.read_text(p) {
    Ok(text) => text,
    Err(e) => e.message,
  }
}

fn lines(p: string) -> number {
  return match fs.open_lines(p) {
    Err(e) => 0,
    Ok(reader) => {
      let first = match fs.next_line(reader) {
        Ok(Some(line)) => string.len(line),
        Ok(None) => 0,
        Err(e) => 0,
      }
      fs.close_lines(reader)
      first
    },
  }
}

fn arrays() -> number {
  let names = ["alpha", "be", "gamma"]
  let kept = array.filter(names, is_short)
  let loud = array.map(names, shout)
  let more = array.concat(names, loud)
  let one = array.push(names, "delta")
  let widths = array.zip(names, loud, fn(a: string, b: string) -> number { return string.len(a) + string.len(b) })
  let found = match array.index_of(names, "be") {
    Some(i) => i,
    None => 0,
  }
  let has = array.contains(names, "be")
  return array.len(kept) + array.len(loud) + array.len(more) + array.len(one)
    + array.len(widths) + found + array.sum(array.range(3))
}

fn holders() -> number {
  let seen = set.create(["a"])
  let empty = set.create<number>()
  mut seen.add("b")
  let _had = seen.has("a")
  mut seen.remove("a")
  let few = set.unique([1, 1, 2])
  let count = store.create(0)
  mut count.set(2)
  mut count.update(fn(n) { return n + 1 })
  let q = collections.deque([1, 2])
  let none = collections.deque<string>()
  mut q.push_back(3)
  mut q.push_front(0)
  // A pop changes the deque, so it is a `mut` statement and its value is
  // read with the matching peek first (D5, G423 step 2).
  let front = match q.peek_front() {
    Some(v) => v,
    None => 0,
  }
  mut q.pop_front()
  let back = match q.peek_back() {
    Some(v) => v,
    None => 0,
  }
  mut q.pop_back()
  let peeked = match q.peek_front() {
    Some(v) => v,
    None => 0,
  }
  let tail = match q.peek_back() {
    Some(v) => v,
    None => 0,
  }
  return seen.size() + array.len(seen.values()) + empty.size() + array.len(few)
    + count.get() + q.len() + array.len(q.values()) + none.len()
    + front + back + peeked + tail
}

fn records() -> number {
  let counts: Record<string, number> = { a: 1, b: 2 }
  let with_c = record.set(counts, "c", 3)
  let without_a = record.remove(with_c, "a")
  let present = record.has(without_a, "b")
  let n = match record.get(without_a, "b") {
    Some(v) => v,
    None => 0,
  }
  return n + array.len(record.keys(without_a)) + array.len(record.values(without_a))
}

fn strings() -> string {
  let parts = string.split("a,b,c", ",")
  let padded = string.pad_start("7", 3, "0")
  let sliced = string.slice("abcdef", 1, 3)
  let at = match string.index_of("abcdef", "cd", 0) {
    Some(i) => string.from(i),
    None => "none",
  }
  return string.join(parts, "-") + padded + sliced + at
    + string.replace_all("a.b", ".", "/") + string.repeat("x", 2)
    + string.trim("  y  ") + string.lower("Z") + string.from(string.contains("ab", "a"))
    + string.from(string.starts_with("ab", "a")) + string.from(string.ends_with("ab", "b"))
    + string.trim_start(" a") + string.trim_end("a ")
}

fn numbers() -> number {
  return math.abs(-1) + math.min(1, 2) + math.max(1, 2) + math.floor(1.5)
    + math.ceil(1.2) + math.round(1.5) + math.trunc(1.9) + math.sqrt(4)
    + math.pow(2, 3) + math.clamp(5, 0, 3) + math.sign(-2) + math.imul(2, 3)
    + math.PI + math.E
}

fn widened() -> number {
  let big: bigint = match bigint.from_number(42) {
    Ok(b) => b + 1n,
    Err(_) => 0n,
  }
  return match bigint.to_number(big) {
    Ok(n) => n,
    Err(_) => 0,
  }
}

fn paths() -> string {
  return path.join(["a", "b"]) + path.dirname("a/b") + path.basename("a/b")
    + path.extname("a.md") + path.normalize("a//b") + path.relative("a", "a/b")
    + string.from(path.is_absolute("/a"))
}

fn patterns() -> number {
  let all = regex.find_all("[a-z]+", "ab cd")
  let groups = regex.captures("([a-z])([a-z])", "ab")
  let every = regex.captures_all("([a-z])", "ab")
  let pieces = regex.split(",", "a,b")
  return array.len(all) + array.len(groups) + array.len(every) + array.len(pieces)
    + string.len(regex.find_first("[a-z]+", "ab"))
    + string.len(regex.replace_all("a", "a", "b"))
    + match regex.matches("a", "a") { true => 1, false => 0, }
}

fn clocks() -> number {
  let at = time.now()
  let iso = time.format_iso(at)
  let back = match time.parse_iso(iso) {
    Some(ms) => ms,
    None => 0,
  }
  return time.year(at) + time.month(at) + time.day(at)
    + time.add_days(at, 1) + time.add_hours(at, 1) + back
}

async fn waits() -> void {
  await time.sleep(time.Duration.ms(1))
  await timers.sleep(1)
  let t = timers.after(1, fn() -> void { io.print("") })
  let e = timers.every(1, fn() -> void { io.print("") })
  timers.cancel(timers.unref(t))
  timers.cancel(e)
}

fn page() -> string {
  dom.set_title(dom.title())
  let mounted = match dom.element_by_id("root") {
    Some(_) => "mounted",
    None => "",
  }
  let saved = match storage.set("k", "v") {
    Ok(_) => "saved",
    Err(e) => match e.kind {
      "quota" => e.message,
      "unavailable" => e.message,
    },
  }
  let kept = match storage.get("k") {
    Some(v) => v,
    None => "",
  }
  storage.remove("k")
  console.log(mounted)
  console.warn(saved)
  console.error(kept)
  return dom.location().host
}

fn environment() -> string {
  let home = match process.env("HOME") {
    Some(v) => v,
    None => "",
  }
  process.set_exit_code(0)
  return home + process.cwd() + string.from(array.len(process.args()))
    + string.from(process.exit_code())
}

pub fn main() -> void {
  io.println(string.from(arrays() + records() + numbers() + widened() + patterns() + clocks() + holders()))
  io.eprintln(strings() + paths() + environment() + page())
  io.print("")
  io.eprint("")
  io.inspect(1)
  io.println(io.render(1))
  io.println(string.from(io.is_terminal()))
  io.println(string.from(io.stdin_is_terminal()))
  io.println(string.from(width("ab")))
  io.println(string.from(transformed(Some("ab"), ["a"])))
  io.println(required(None))
  io.println(string.from(array.len(files("."))))
  io.println(string.from(decoded("{}")))
  io.println(read("/nonexistent"))
  io.println(string.from(lines("/nonexistent")))
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "a modeled signature rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}

/// The network modules' rows (G895's second batch), each called the way the
/// runtime declares it, in one module that must build clean. A row written
/// tighter than its runtime fails here before any program meets it: an
/// `int` port where `number` is declared, a sync and an async `http.listen`
/// handler, and the `websocket` registrations on a socket from `connect`.
#[test]
fn the_network_rows_accept_the_calls_they_describe() {
    let source = r#"module ok

import std/array
import std/bytes
import std/dns
import std/fetch
import std/html
import std/http
import std/io
import std/net
import std/record
import std/tls
import std/url
import std/websocket

fn sync_handler(req: http.Request) -> Result<http.Response, string> {
  let name = match http.header(req, "x-name") {
    Some(v) => v,
    None => match http.query_param(req, "name") {
      Some(v) => v,
      None => http.path(req) + http.raw(req),
    },
  }
  let fields = record_size(http.query(req)) + record_size(http.form(req))
  return match http.segments(req) {
    ["json"] => Ok(http.json(200, { name: name, fields: fields })),
    ["html"] => Ok(http.html(200, html.text(name))),
    ["away"] => Ok(http.redirect(302, "/")),
    else => Ok(http.with_header(http.text(404, name), "x-why", "none")),
  }
}

fn record_size(r: Record<string, string>) -> number {
  return array.len(record.keys(r))
}

async fn async_handler(req: http.Request) -> Result<http.Response, string> {
  return Ok(http.text(200, http.path(req)))
}

fn sockets(port: int) -> void {
  let s = net.connect("127.0.0.1", port)
  net.no_delay(s, true)
  net.send(s, "hi")
  let addr = match net.peer_address(s) {
    Some(a) => a,
    None => "",
  }
  let peer = match net.peer_port(s) {
    Some(p) => p,
    None => 0,
  }
  io.println(addr + "${peer}")
  net.close(s)
  net.destroy(s)
  let ws = websocket.connect_with("ws://127.0.0.1:1", ["chat"])
  websocket.on_open(ws, fn() { io.println(websocket.protocol(ws)) })
  websocket.on_message(ws, fn(text: string) { io.println(text) })
  websocket.on_close(ws, fn(code: number, reason: string) { io.println(reason) })
  websocket.on_error(ws, fn() { io.println("error") })
  let sent = websocket.send(ws, "x") && websocket.send_bytes(ws, bytes.from_text("x"))
  io.println(match sent && websocket.is_open(ws) { true => "open", false => "closed", })
  websocket.close(websocket.connect("ws://127.0.0.1:1"))
  websocket.close(ws, 4000)
  websocket.close(ws, 1000, "done")
}

fn urls() -> string {
  let q = url.to_query(url.query_params("a=1&b=2"))
  let one = match url.query_param(q, "a") {
    Some(v) => v,
    None => "",
  }
  let parsed = match url.parse("https://example.com/a") {
    Ok(u) => url.format(u),
    Err(e) => e,
  }
  let joined = match url.join("https://example.com/a/", "b") {
    Ok(u) => u.path,
    Err(e) => e,
  }
  let decoded = match url.decode_component(url.encode_component("a b")) {
    Ok(t) => t,
    Err(e) => e,
  }
  return one + parsed + joined + decoded
}

async fn dial(port: int) -> string {
  let host = match await dns.lookup("localhost") {
    Ok(a) => a,
    Err(e) => e,
  }
  let tls_ok = match await tls.connect("localhost", port, 1000) {
    Ok(s) => {
      net.close(s)
      "ok"
    },
    Err(e) => e,
  }
  let got = match await fetch.post("http://127.0.0.1:1/", { a: 1 }) {
    Ok(r) => match fetch.to_text(r) {
      Ok(t) => t,
      Err(e) => e,
    },
    Err(e) => e.message,
  }
  return host + tls_ok + got
}

pub async fn main() -> void {
  let port = 0
  match await http.listen("127.0.0.1", port, sync_handler) {
    Ok(server) => net.stop(server),
    Err(e) => io.println(e.message),
  }
  match await http.listen("127.0.0.1", port, async_handler) {
    Ok(server) => io.println("${net.port(server)}"),
    Err(e) => io.println(e.message),
  }
  match await websocket.listen("127.0.0.1", port, fn(s: websocket.Socket) { websocket.close(s) }) {
    Ok(server) => {
      io.println("${websocket.port(server)}")
      websocket.stop(server)
    },
    Err(e) => io.println(e.message),
  }
  match await net.listen("127.0.0.1", port, fn(s: net.Socket) { net.send_bytes(s, bytes.from_text("x")) }) {
    Ok(server) => net.stop(server),
    Err(e) => io.println(e.message),
  }
  sockets(port)
  let dialed = await dial(port)
  io.println(urls() + dialed)
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "a network row rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}

/// The rows of G895's last batch for `std/bytes`, `std/crypto`,
/// `std/encoding`, `std/intl` and `std/log`, each called the way the runtime
/// declares it, in one module that must build clean: `bytes.slice` with and
/// without its end, an `int` where `number` is declared, `log.with_fields`
/// with a record of fields.
#[test]
fn the_codec_rows_accept_the_calls_they_describe() {
    let source = r#"module ok

import std/bytes
import std/crypto
import std/encoding
import std/intl
import std/log

fn codecs() -> string {
  let raw = bytes.from_text("hello")
  let n: int = 2
  let part = bytes.slice(raw, 0, n)
  let rest = bytes.slice(raw, n)
  let joined = bytes.join([part, rest, bytes.concat(part, rest)])
  let byte = match bytes.get(joined, 0) {
    Some(b) => b,
    None => 0,
  }
  let at = match bytes.index_of(joined, part) {
    Some(i) => i,
    None => -1,
  }
  let same = bytes.equals(part, rest) || bytes.starts_with(joined, part)
  let decoded = match bytes.from_hex(bytes.to_hex(raw)) {
    Ok(b) => match bytes.to_text(b) {
      Ok(t) => t,
      Err(e) => e.message,
    },
    Err(e) => e.message,
  }
  let others = bytes.to_base64(raw) + bytes.to_base64url(raw) + bytes.to_base32(raw)
  let back = match bytes.from_array(bytes.to_array(raw)) {
    Ok(b) => bytes.len(b),
    Err(e) => 0,
  }
  let decoded64 = match bytes.from_base64(others) {
    Ok(b) => bytes.len(b),
    Err(e) => 0,
  }
  let decoded64url = match bytes.from_base64url(others) {
    Ok(b) => bytes.len(b),
    Err(e) => 0,
  }
  let decoded32 = match bytes.from_base32(others) {
    Ok(b) => bytes.len(b),
    Err(e) => 0,
  }
  let hashes = crypto.sha1("a") + crypto.sha256("a") + crypto.sha512("a")
    + crypto.hmac_sha1("k", "a") + crypto.hmac_sha256("k", "a") + crypto.hmac_sha512("k", "a")
    + crypto.random_hex(n) + crypto.random_uuid()
  let digests = [
    crypto.sha1_bytes(raw),
    crypto.sha256_bytes(raw),
    crypto.sha512_bytes(raw),
    crypto.hmac_sha1_bytes(raw, raw),
    crypto.hmac_sha256_bytes(raw, raw),
    crypto.hmac_sha512_bytes(raw, raw),
    crypto.random_bytes(n),
  ]
  let safe = crypto.timing_safe_equal(raw, raw)
  let encoded = encoding.base64_decode(encoding.base64_encode("a"))
    + encoding.base64url_decode(encoding.base64url_encode("a"))
    + encoding.hex_decode(encoding.hex_encode("a"))
  let total = byte + at + back + decoded64 + decoded64url + decoded32 + bytes.len(bytes.join(digests))
  return "${same}${safe}${total}" + decoded + others + hashes + encoded
}

fn formats() -> string {
  let n: int = 3
  let locale = intl.best_locale(["en-US", "fr"])
  let plural = match intl.plural_category(locale, n) {
    "zero" => "0",
    "one" => "1",
    "two" => "2",
    "few" => "f",
    "many" => "m",
    "other" => "o",
  }
  let order = intl.compare(locale, "a", "b")
  let ordinal = match intl.ordinal_category(locale, n) {
    "zero" => "0",
    "one" => "1",
    "two" => "2",
    "few" => "f",
    "many" => "m",
    "other" => "o",
  }
  return intl.format_number(locale, n) + intl.format_fixed(locale, 1.5, n)
    + intl.format_percent(locale, 0.5) + intl.format_currency(locale, 9.5, "EUR")
    + intl.format_date(locale, 0) + intl.format_datetime(locale, 0)
    + intl.format_list(locale, ["a", "b"]) + intl.relative_time(locale, -1, "day")
    + "${order}" + plural + ordinal
}

pub fn main() -> void {
  log.debug(codecs())
  log.info(formats())
  log.warn("w")
  log.error("e")
  log.with_fields("info", "request", { path: "/", status: 200 })
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "a codec, intl or log row rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}

/// The rows of G895's last batch for `std/random`, `std/stream`,
/// `std/taint` and `std/test`, each called the way the runtime declares it,
/// in one module that must build clean: `test.property` with and without
/// its count, an untyped predicate typed from the stream, and a `Tainted`
/// value through `sanitize` to `expose`.
#[test]
fn the_generator_and_taint_rows_accept_the_calls_they_describe() {
    let source = r#"module ok

import std/array
import std/random
import std/stream
import std/taint
import std/test

fn clean(raw: string) -> string {
  return raw
}

pub fn main() -> void {
  let rng: random.Rng = random.seeded(42)
  let n: int = 10
  let ints: stream.Stream<number> = stream.ints()
  let checks = [
    test.property(fn(k: number) -> bool { return k == k }, ints),
    test.property(fn(b: bool) -> bool { return b || !b }, stream.bools(), n),
    test.property(fn(s) { return s != "" }, stream.from(["a", "b"])),
  ]
  let tainted: taint.Tainted<string> = taint.taint("<b>")
  let trusted: taint.Trusted<string> = taint.sanitize(tainted, clean)
  let shown: string = taint.expose(trusted) + taint.reveal_tainted(tainted)
  let count: number = taint.expose(taint.trust_unchecked(5))
  print("${rng.next()}${array.len(checks)}${count}" + shown)
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "a random, stream, taint or test row rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}

/// The rows of the five `std/task` joins, each called the way the runtime
/// declares it, in one module that must build clean: thunks written as
/// lambdas and by name, sync, `async` and both in one array, an array value
/// of `async` thunks, and the settled pair read through `task.Settled`.
#[test]
fn the_task_joins_accept_the_calls_they_describe() {
    let source = r#"module ok

import std/array
import std/task

fn cached() -> int {
  return 1
}

async fn fresh() -> int {
  return 2
}

fn label(s: task.Settled<int>) -> string {
  return match s.ok {
    true => "ok",
    false => "failed",
  }
}

pub async fn main() -> void {
  let both: Array<int> = await task.all([cached, fresh])
  let lambdas: Array<int> = await task.all([fn() { return 1 }, async fn() { return await fresh() }])
  let first: int = await task.race([fresh, cached])
  let thunks = array.map([1, 2, 3], fn(n: number) -> async fn() -> number {
    return async fn() -> number { return n * 2 }
  })
  let pooled: Array<number> = await task.pool(2, thunks)
  let settled: Array<task.Settled<int>> = await task.all_settled([cached, fresh])
  let bounded = await task.pool_settled(1, [fresh])
  print("${array.len(both)}${array.len(lambdas)}${first}${array.len(pooled)}${label(settled[0])}${array.len(bounded)}")
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "a std/task row rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}

/// How much of the stdlib surface carries a type, pinned.
///
/// `modeled` is a signature with a type in every position, `partially_modeled`
/// one the checker renders with a `?`, `unmodeled` an export the tables hold
/// no type for. They are disjoint and sum to the export total.
///
/// The numbers are asserted exactly, not as a floor, because both directions
/// are worth seeing: a row added without its counts updated, and a row lost.
/// When you model something, move these.
#[test]
fn the_stdlib_coverage_counts_are_pinned() {
    let (modeled, partial, unmodeled, total) = glyph_cli::llms::stdlib_coverage();
    assert_eq!(
        (modeled, partial, unmodeled),
        // std/fetch (D96) added its 14 exports with the rows std/http's client
        // names already had: fetch_of modeled, eight partial, five types.
        // std/schema's type-only `Issue` (G644) adds one unmodeled row.
        // `option.from_optional` (G393a) adds one with its signature
        // withheld: its parameter is a read no Glyph type spells (D102).
        // `option.map`, `option.unwrap_or` (G804) and `array.all` (G787)
        // add three, each modeled all the way down.
        // G895's first batch moves six partial rows to modeled
        // (`array.contains`, `index_of`, `push`, `path.join`, `record.set`,
        // `string.join`) and gives five unmodeled exports their rows
        // (`option.Some`, `option.None`, `result.Ok`, `result.Err`,
        // `result.all`).
        // G895's network batch moves 32 partial rows to modeled and gives
        // 30 unmodeled exports their rows in `std/http`, `std/net`,
        // `std/url` and `std/websocket`. `http.json`'s is partial, since its
        // body is `unknown`, as the `post`, `put` and `patch` bodies stay.
        // `http.listen`'s handler, a function of either kind (record 389),
        // moves its row to modeled.
        // G895's last batch moves eight partial rows to modeled (six in
        // `std/bytes`, the two `std/intl` categories) and gives 51 unmodeled
        // exports their rows in `std/bytes`, `std/crypto`, `std/encoding`,
        // `std/intl` and `std/log`, and ten more in `std/random`,
        // `std/stream`, `std/taint` and `std/test`.
        // The five `std/task` joins get their rows, each taking an array of
        // thunks of either kind (record 390).
        // `time.debounce` gets its row, a type parameter that takes only a
        // function (record 391).
        // `option.ok_or` (G873) adds one row, modeled all the way down.
        // `regex.escape`, `regex.replace_all_literal` and `html.escape` add
        // three, each modeled (record 413 B).
        // `string.chars` adds one, modeled (0.1.298).
        // `regex.from_trusted` and its eight `_with` functions add nine,
        // each modeled; the three new types (`regex.Pattern`, `Regex`,
        // `RegexError`) have no call signature (G409).
        // `html.text`, `raw` and `join` add three, each modeled, and
        // `html.Html` has no call signature (G410).
        // `html.markup` adds one, modeled, and `html.Markup` has no call
        // signature (G920). `regex.replace_all_template` and its `_with`
        // twin add two, modeled, and `regex.Template` has no call signature
        // (G921). `regex.replace_all_literal` and its `_with` twin are
        // removed, two modeled rows fewer (0.1.301).
        // `path.within` adds one, modeled, and `path.PathError` and
        // `PathErrorKind` have no call signature (G949).
        (325, 12, 61),
        "stdlib coverage moved: {modeled} modeled, {partial} partial, {unmodeled} unmodeled \
         over {total} exports. If that is the change you made, update this pin."
    );
    assert_eq!(modeled + partial + unmodeled, total);
}

/// Every module this release modeled, and exactly what is left in each.
///
/// A count alone does not say a module regressed while another gained; this
/// does. Each row names the exports whose signature still renders a `?` and
/// the exports that carry no signature at all, and every one of those names
/// has a reason that is written down beside its row in
/// `glyph-typechecker/src/stdlib.rs`. An empty pair is a module modeled all
/// the way down.
///
/// When a row here shrinks, that is the release doing its job; update it. When
/// one grows, a signature was loosened and this is where it shows.
#[test]
fn the_modeled_modules_have_exactly_the_holes_they_document() {
    let expected: [(&str, &[&str], &[&str]); 28] = [
        // Modeled all the way down since G895's first batch.
        ("std/array", &[], &[]),
        // G895's last batch. What is left is a type or, in `std/bytes`, the
        // `empty` constant, neither of which has a call signature.
        ("std/bytes", &[], &["Bytes", "BytesError", "empty"]),
        ("std/crypto", &[], &[]),
        ("std/encoding", &[], &[]),
        ("std/intl", &[], &[]),
        ("std/log", &[], &["Level"]),
        ("std/random", &[], &["Rng"]),
        ("std/stream", &[], &["Stream"]),
        ("std/taint", &[], &["Tainted", "Trusted"]),
        ("std/test", &[], &[]),
        // Three types and the constant holding the payload-free `ErrorKind`
        // variants, which a program reaches through a match arm.
        ("std/fs", &[], &["ErrorKind", "FileInfo", "FsError", "LineReader"]),
        // Both render anything, the way `string.from` does.
        ("std/io", &["inspect", "render"], &[]),
        ("std/math", &[], &[]),
        // The two conversions (G571), modeled all the way down.
        ("std/bigint", &[], &[]),
        // `within`'s error type and the constant holding the payload-free
        // `PathErrorKind` variants (G949).
        ("std/path", &[], &["PathError", "PathErrorKind"]),
        ("std/process", &[], &[]),
        ("std/record", &[], &[]),
        // The pattern, compiled-pattern and error types (G409), and the
        // replacement template (G921).
        ("std/regex", &[], &["Pattern", "Regex", "RegexError", "Template"]),
        // `from` renders anything.
        ("std/string", &["from"], &[]),
        // `debounce` takes any function and answers its type (record 391).
        ("std/time", &[], &[]),
        // `Timer` is the opaque handle type.
        ("std/timers", &[], &["Timer"]),
        // The joins take thunks of either kind (record 390). `Settled` is
        // the outcome type.
        ("std/task", &[], &["Settled"]),
        // The three host modules (G254), modeled all the way down. What is
        // left in each is a type, which has no call signature.
        ("std/console", &[], &[]),
        ("std/dom", &[], &["Element", "HtmlElement"]),
        ("std/storage", &[], &["StorageError"]),
        // The three state holders (G423). What is left in each is its type,
        // whose member table is published under `members` instead.
        ("std/collections", &[], &["Deque"]),
        ("std/set", &[], &["Set"]),
        ("std/store", &[], &["Store"]),
    ];
    let (partial, absent) = glyph_cli::llms::stdlib_signature_holes();
    for (module, want_partial, want_absent) in expected {
        let mut got_partial: Vec<&str> = partial
            .iter()
            .filter(|(m, _)| m == module)
            .map(|(_, n)| n.as_str())
            .collect();
        got_partial.sort_unstable();
        assert_eq!(
            got_partial, want_partial,
            "{module}'s set of signatures carrying a `?` changed"
        );
        let mut got_absent: Vec<&str> = absent
            .iter()
            .filter(|(m, _)| m == module)
            .map(|(_, n)| n.as_str())
            .collect();
        got_absent.sort_unstable();
        assert_eq!(
            got_absent, want_absent,
            "{module}'s set of exports with no signature changed"
        );
    }
}

/// `time.debounce`'s row (records 391 and 392), called the way the runtime
/// declares it, in one module that must build clean: a function by name
/// taking no arguments, one taking two, an annotated lambda and an `async
/// fn`, each result called with the wrapped function's own arguments and
/// held as a sync function returning `void`.
#[test]
fn time_debounce_accepts_the_calls_it_describes() {
    let source = r#"module ok

import std/time

fn tick() -> void {
  print("tick")
}

fn save(id: string, n: int) -> void {
  print("${id} ${n}")
}

async fn flush() -> void {
  print("flush")
}

pub fn main() -> void {
  let wait = time.Duration.ms(50)
  let t = time.debounce(wait, tick)
  let s = time.debounce(wait, save)
  let l = time.debounce(wait, fn(x: number) -> void { print("${x}") })
  let f = time.debounce(wait, flush)
  t()
  s("a", 1)
  l(2)
  keep(f)
  keep_save(s)
}

fn keep(f: fn() -> void) -> void {
  print("kept")
}

fn keep_save(f: fn(string, int) -> void) -> void {
  print("kept")
}
"#;
    let root = unique_tmp();
    fs::write(root.join("src").join("main.glyph"), source).expect("write module");
    let report = build_project_inner(&root.join("src"), &root.join("out"), false)
        .expect("build did not run");
    assert!(
        !report.has_errors(),
        "time.debounce's row rejects a call the runtime accepts:\n{}",
        report.diagnostics.join("\n")
    );
}
