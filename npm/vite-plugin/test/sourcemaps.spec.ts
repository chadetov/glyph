// The source-map chain, checked end to end (decision record 208, R17).
//
// A position in code the user runs has to come back to the `.glyph` line it
// was written on, through every map between the two. Three checks:
//
//   1. Vite dev. `gen/app.ts` fetched through the dev server carries a map
//      that resolves a line inside `Counter` to `src/app.glyph` at that line.
//   2. Production. `vite build --sourcemap` on a fixture whose button handler
//      throws at a known `.glyph` line; Chromium clicks it, and the minified
//      stack is resolved through the bundle's map, the way an error tracker
//      would, to `src/app.glyph:<line>`.
//   3. `glyph run`. A throw prints its frames at `src/main.glyph` on stderr.
//
// Every position is resolved with the pinned `source-map` package. A frame
// that resolves to `gen/`, `dist/` or a temp path fails the check: it is a
// position the user cannot open, and so does a resolved path that does not
// exist on disk. Under `glyph run` exactly three kinds of frame are exempt:
// the entrypoint shim (`__glyph_run.ts` directly inside
// `glyph-run-cache/<key>/`), which has no `.glyph` behind it, Node's own
// `node:internal/*` frames, and the `tsx` loader's. Any other file in the run
// cache is an emitted module whose map did not apply, which is the failure.
//
// The fixtures are examples/apps/todo moved to the `src/` layout, under
// test/.run, so nothing in the repository is edited. The compiler is the one
// GLYPH_BINARY names, else the release build in this repository.

import { test, expect } from "@playwright/test";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { SourceMapConsumer, type RawSourceMap } from "source-map";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../..");
const todo = path.join(repo, "examples/apps/todo");
const binary =
  process.env.GLYPH_BINARY ??
  path.join(repo, "glyph-compiler/target/release", process.platform === "win32" ? "glyph.exe" : "glyph");
const viteBin = path.join(here, "node_modules/vite/bin/vite.js");

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const fixtures: string[] = [];
const servers: ChildProcess[] = [];

test.beforeAll(() => {
  if (!fs.existsSync(binary)) {
    throw new Error(`no glyph binary at ${binary}; build it (cargo build --release) or set GLYPH_BINARY`);
  }
});

test.afterAll(async () => {
  for (const s of servers) {
    if (s.exitCode === null) {
      s.kill();
      await new Promise((r) => s.once("exit", r));
    }
  }
  if (!process.env.GLYPH_KEEP_FIXTURE) for (const d of fixtures) fs.rmSync(d, { recursive: true, force: true });
});

// ---------------------------------------------------------------------------
// Fixtures

/** A fresh project under test/.run: the todo app's sources in `src/`. */
function todoFixture(name: string): string {
  const run = path.join(here, ".run");
  fs.mkdirSync(run, { recursive: true });
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(run, `${name}-`)));
  fixtures.push(dir);
  fs.mkdirSync(path.join(dir, "src"));
  for (const f of ["app.glyph", "main.glyph"]) fs.copyFileSync(path.join(todo, f), path.join(dir, "src", f));
  fs.copyFileSync(path.join(todo, "index.html"), path.join(dir, "index.html"));
  const manifest = JSON.parse(fs.readFileSync(path.join(todo, "package.json"), "utf8"));
  manifest.glyph = { src: "src" };
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(manifest, null, 2) + "\n");

  // The project's installed compiler is the repository's launcher package,
  // pointed at the binary under test (GLYPH_BINARY in the server's env).
  const scope = path.join(dir, "node_modules/@glyphlang");
  fs.mkdirSync(scope, { recursive: true });
  fs.symlinkSync(path.join(repo, "npm/glyph"), path.join(scope, "glyph"), "dir");

  const plugin = path.join(repo, "npm/vite-plugin/index.js");
  fs.writeFileSync(
    path.join(dir, "vite.config.js"),
    `import glyph from ${JSON.stringify(plugin)};\n` +
      `import react from "@vitejs/plugin-react";\n` +
      `export default { plugins: [glyph(), react()], server: { host: "127.0.0.1" }, preview: { host: "127.0.0.1" }, clearScreen: false };\n`,
  );
  return dir;
}

function edit(file: string, from: string, to: string) {
  const text = fs.readFileSync(file, "utf8");
  if (!text.includes(from)) throw new Error(`${file} does not contain ${JSON.stringify(from)}`);
  fs.writeFileSync(file, text.replace(from, to));
}

/** The 1-based line of the only line in `file` that contains `needle`. */
function lineOf(file: string, needle: string): number {
  const lines = fs.readFileSync(file, "utf8").split("\n");
  const hits = lines.flatMap((l, i) => (l.includes(needle) ? [i + 1] : []));
  if (hits.length !== 1) throw new Error(`${file}: expected one line containing ${JSON.stringify(needle)}, found ${hits.length}`);
  return hits[0];
}

const toolEnv = () => ({ ...process.env, GLYPH_BINARY: binary, NO_COLOR: "1", FORCE_COLOR: "0" });

/** Start `vite <args>` in `dir` and wait for its URL. */
async function startVite(dir: string, args: string[]): Promise<{ url: string; log: () => string }> {
  const port = 5900 + ((process.pid + servers.length * 37) % 300);
  const child = spawn(process.execPath, [viteBin, ...args, "--port", String(port), "--strictPort"], {
    cwd: dir,
    env: toolEnv(),
    stdio: ["ignore", "pipe", "pipe"],
  });
  servers.push(child);
  let log = "";
  child.stdout!.setEncoding("utf8").on("data", (d: string) => (log += d));
  child.stderr!.setEncoding("utf8").on("data", (d: string) => (log += d));
  const url = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 180_000;
  while (!log.includes(url)) {
    if (child.exitCode !== null) throw new Error(`vite ${args.join(" ")} exited (${child.exitCode}):\n${log}`);
    if (Date.now() > deadline) throw new Error(`vite ${args.join(" ")} did not start:\n${log}`);
    await sleep(200);
  }
  return { url, log: () => log };
}

// ---------------------------------------------------------------------------
// Resolving positions

/**
 * Where a resolved source path must not be: an emitted tree or a temp
 * directory. Each is a place the user does not edit.
 */
function unopenable(file: string): string | null {
  const p = file.split(path.sep).join("/");
  const segs = p.split("/");
  if (segs.includes("gen")) return "an emitted file under gen/";
  if (segs.includes("dist")) return "a bundle under dist/";
  if (p.includes("glyph-run-cache")) return "the glyph run cache";
  const temps = new Set(["/tmp", "/var/folders", "/private/tmp", "/private/var/folders"]);
  for (const t of [os.tmpdir(), safeRealpath(os.tmpdir())]) temps.add(t.split(path.sep).join("/"));
  for (const t of temps) if (p === t || p.startsWith(t + "/")) return `a temp path (${t})`;
  return null;
}

function safeRealpath(p: string): string {
  try {
    return fs.realpathSync(p);
  } catch {
    return p;
  }
}

function inlineMap(code: string): RawSourceMap {
  const m = code.match(/\/\/# sourceMappingURL=data:application\/json;(?:charset=utf-8;)?base64,([A-Za-z0-9+/=]+)\s*$/);
  if (!m) throw new Error(`no inline source map at the end of:\n${code.slice(-400)}`);
  return JSON.parse(Buffer.from(m[1], "base64").toString("utf8"));
}

/** A map's source as an absolute path, read the way a consumer reads it. */
function sourcePath(map: RawSourceMap, source: string, mapDir: string): string {
  if (path.isAbsolute(source)) return source;
  if (source.startsWith("file://")) return fileURLToPath(source);
  return path.resolve(mapDir, map.sourceRoot ?? "", source);
}

type Resolved = { source: string; line: number; column: number | null };

async function resolve(map: RawSourceMap, mapDir: string, line: number, column: number): Promise<Resolved | null> {
  return SourceMapConsumer.with(map, null, (c) => {
    const p = c.originalPositionFor({ line, column });
    if (p.source === null || p.line === null) return null;
    return { source: sourcePath(map, p.source, mapDir), line: p.line, column: p.column };
  });
}

/** Every distinct source a map's mappings land in. */
async function mappedSources(map: RawSourceMap, mapDir: string): Promise<string[]> {
  return SourceMapConsumer.with(map, null, (c) => {
    const seen = new Set<string>();
    c.eachMapping((m) => {
      if (m.source !== null) seen.add(sourcePath(map, m.source, mapDir));
    });
    return [...seen];
  });
}

const show = (r: Resolved) => `${r.source}:${r.line}:${r.column}`;

// ---------------------------------------------------------------------------
// 1. Vite dev

test("Vite dev: gen/app.ts maps Counter's lines to src/app.glyph", async () => {
  const dir = todoFixture("dev");
  const appGlyph = path.join(dir, "src/app.glyph");
  const { url } = await startVite(dir, []);

  const res = await fetch(`${url}/gen/app.ts`);
  expect(res.status).toBe(200);
  const code = await res.text();
  const map = inlineMap(code);
  // The module's URL is /gen/app.ts, so its map's relative sources are read
  // against gen/ on disk.
  const mapDir = path.join(dir, "gen");

  // The `+` button inside Counter. Its label is a string literal on one
  // `.glyph` line, and it is the only `"+"` the module emits.
  const want = lineOf(appGlyph, "}}>+</button>");
  const genLines = code.split("\n");
  const hits = genLines.flatMap((l, i) => (l.includes('"+"') ? [{ line: i + 1, column: l.indexOf('"+"') }] : []));
  expect(hits, 'the served module emits Counter\'s "+" label once').toHaveLength(1);
  const got = await resolve(map, mapDir, hits[0].line, hits[0].column);
  expect(got, `served line ${hits[0].line} resolves to nothing`).not.toBeNull();
  console.log(`dev: gen/app.ts:${hits[0].line}:${hits[0].column} -> ${show(got!)}`);
  expect(got!.source).toBe(appGlyph);
  expect(got!.line).toBe(want);

  // Counter's other statement lines resolve to themselves too, and every
  // mapping into Counter's span names src/app.glyph.
  const first = lineOf(appGlyph, "pub component Counter()");
  const last = first + fs.readFileSync(appGlyph, "utf8").split("\n").slice(first - 1).findIndex((l) => l === "}");
  const lines = new Set<number>();
  await SourceMapConsumer.with(map, null, (c) => {
    c.eachMapping((m) => {
      if (m.source === null || m.originalLine < first || m.originalLine > last) return;
      expect(sourcePath(map, m.source, mapDir)).toBe(appGlyph);
      lines.add(m.originalLine);
    });
  });
  for (const needle of ["useState(0)", "}}>-</button>", "<span>{count}</span>"]) {
    const l = lineOf(appGlyph, needle);
    expect(lines.has(l), `src/app.glyph:${l} (${needle}) has no mapping`).toBe(true);
  }

  for (const s of await mappedSources(map, mapDir)) {
    expect(unopenable(s), `the dev map names ${s}`).toBeNull();
    expect(fs.existsSync(s), `the dev map names ${s}, which does not exist`).toBe(true);
  }
});

// ---------------------------------------------------------------------------
// 2. Production

test("vite build --sourcemap: a minified throw resolves to src/app.glyph", async ({ page }) => {
  const dir = todoFixture("build");
  const appGlyph = path.join(dir, "src/app.glyph");
  // Counter's `+` handler calls a function that throws on its own line.
  edit(appGlyph, "fn() { set_count(count + 1) }", "fn() { set_count(explode(count)) }");
  edit(
    appGlyph,
    "pub component Counter() {",
    'fn explode(n: number) -> number {\n  return extern_ts("(() => { throw new Error(\'sourcemap probe\') })()")\n}\n\npub component Counter() {',
  );
  const throwLine = lineOf(appGlyph, "throw new Error('sourcemap probe')");
  const callLine = lineOf(appGlyph, "set_count(explode(count))");

  const built = spawnSync(process.execPath, [viteBin, "build", "--sourcemap"], {
    cwd: dir,
    env: toolEnv(),
    encoding: "utf8",
  });
  expect(built.status, `vite build failed:\n${built.stdout}\n${built.stderr}`).toBe(0);

  const { url } = await startVite(dir, ["preview"]);
  const errors: Error[] = [];
  page.on("pageerror", (e) => errors.push(e));
  await page.goto(`${url}/`);
  const plus = page.locator(".counter button").nth(1);
  await expect(plus).toHaveText("+");
  await plus.click();
  const deadline = Date.now() + 10_000;
  while (!errors.some((e) => e.message.includes("sourcemap probe")) && Date.now() < deadline) await sleep(100);
  const error = errors.find((e) => e.message.includes("sourcemap probe"));
  expect(error, "the click throws").toBeTruthy();
  const stack = error!.stack ?? "";
  console.log(`production stack:\n${stack}`);

  // `at name (url:line:col)` or `at url:line:col`, for scripts this server sent.
  const frames = [...stack.matchAll(/\bat (?:.*? \()?(https?:\/\/[^\s)]+):(\d+):(\d+)\)?/g)].map((m) => ({
    url: m[1],
    line: Number(m[2]),
    column: Number(m[3]) - 1, // V8 columns are 1-based, the map's are 0-based
  }));
  expect(frames.length, "the stack has frames from the bundle").toBeGreaterThan(0);

  const resolved: Resolved[] = [];
  for (const f of frames) {
    const asset = path.join(dir, "dist", new URL(f.url).pathname);
    const mapFile = asset + ".map";
    expect(fs.existsSync(mapFile), `no map beside ${asset}`).toBe(true);
    const map = JSON.parse(fs.readFileSync(mapFile, "utf8")) as RawSourceMap;
    const r = await resolve(map, path.dirname(mapFile), f.line, f.column);
    console.log(`  ${f.url}:${f.line}:${f.column + 1} -> ${r ? show(r) : "(unmapped)"}`);
    // An unmapped frame stays in dist/, which the user cannot open.
    expect(r, `${f.url}:${f.line}:${f.column + 1} resolves to nothing, so it stays in dist/`).not.toBeNull();
    expect(unopenable(r!.source), `${f.url}:${f.line} resolves to ${r!.source}`).toBeNull();
    expect(fs.existsSync(r!.source), `${f.url}:${f.line} resolves to ${r!.source}, which does not exist`).toBe(true);
    resolved.push(r!);
  }

  // The top frame is the throw itself, at its line in src/app.glyph.
  expect(resolved[0].source).toBe(appGlyph);
  expect(resolved[0].line).toBe(throwLine);
  // Every frame from the program lands in src/*.glyph; the call that reached
  // the throw is among them.
  const ours = resolved.filter((r) => !r.source.split(path.sep).includes("node_modules"));
  for (const r of ours) expect(r.source, `a program frame resolves to ${show(r)}`).toMatch(/[\\/]src[\\/][^\\/]+\.glyph$/);
  expect(ours.some((r) => r.source === appGlyph && r.line === callLine), `no frame at src/app.glyph:${callLine}`).toBe(true);
});

// ---------------------------------------------------------------------------
// 3. glyph run

const BOOM = `module main

import std/io

fn boom(n: number) -> number {
  return extern_ts("(() => { throw new Error('boom') })()")
}

fn main(argv: Array<string>) -> number {
  io.println("start")
  let x = boom(1)
  return 0
}
`;

test("glyph run: a throw prints its frames at src/main.glyph", () => {
  const run = path.join(here, ".run");
  fs.mkdirSync(run, { recursive: true });
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(run, "run-")));
  fixtures.push(dir);
  fs.mkdirSync(path.join(dir, "src"));
  fs.writeFileSync(path.join(dir, "package.json"), '{"name":"boom","private":true,"glyph":{"src":"src"}}\n');
  fs.writeFileSync(path.join(dir, "src/main.glyph"), BOOM);
  const mainGlyph = path.join(dir, "src/main.glyph");

  const out = spawnSync(binary, ["run", "src/main.glyph"], { cwd: dir, env: toolEnv(), encoding: "utf8" });
  const stderr = out.stderr;
  console.log(`glyph run stderr:\n${stderr}`);
  expect(out.status, "the program throws").not.toBe(0);
  expect(stderr).toContain("Error: boom");

  const frames = [...stderr.matchAll(/^\s+at (?:(\S+) \()?(.+?):(\d+):(\d+)\)?$/gm)].map((m) => ({
    fn: m[1] ?? "",
    file: m[2],
    line: Number(m[3]),
  }));
  for (const [fn, want] of [
    ["boom", 6],
    ["main", 11],
  ] as const) {
    const f = frames.find((x) => x.fn === fn);
    expect(f, `no \`at ${fn} (...)\` frame`).toBeTruthy();
    // Node prints the absolute path it resolved.
    expect(f!.file).toBe(mainGlyph);
    expect(f!.line).toBe(want);
  }
  for (const f of frames) {
    if (exemptRunFrame(f.file)) continue;
    const where = `\`at ${f.fn} (${f.file}:${f.line})\``;
    expect(unopenable(f.file), where).toBeNull();
    expect(f.file, `${where} is not a .glyph file under src/`).toMatch(/[\\/]src[\\/][^\\/]+\.glyph$/);
    expect(fs.existsSync(f.file), `${where} names a file that does not exist`).toBe(true);
  }
});

/**
 * The frames `glyph run` prints that are not the program's: the entrypoint
 * shim, directly inside `glyph-run-cache/<key>/`; Node's `node:internal/*`
 * frames; and the `tsx` loader's (`tsx/dist/*` in some `node_modules`).
 */
function exemptRunFrame(file: string): boolean {
  if (file.startsWith("node:internal/")) return true;
  const segs = file.split(path.sep);
  const n = segs.length;
  if (n >= 3 && segs[n - 1] === "__glyph_run.ts" && segs[n - 3] === "glyph-run-cache") return true;
  const t = segs.lastIndexOf("tsx");
  return t > 0 && segs[t - 1] === "node_modules" && segs[t + 1] === "dist";
}
