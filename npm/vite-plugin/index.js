// @glyphlang/vite-plugin: run the Glyph compiler inside Vite.
//
// In `vite` (dev) it starts `glyph build <src> --out <out> --watch --json`
// beside the dev server and stops it with the server. Each build's JSON report
// decides what the page sees: a clean build hands the files whose bytes changed
// to Vite's own change handling, so React Fast Refresh swaps a component in
// place, and a build with errors puts the first one in Vite's error overlay at
// its `.glyph` file and line. In `vite build` it runs one `glyph build` and a
// failed build fails the bundle.
//
// The compiler is always the project's own: `@glyphlang/glyph` is a peer
// dependency and its launcher's resolver finds the platform binary, so the
// plugin and `npx glyph` run the same compiler.

import { spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

const PLUGIN = "glyph";

// The kinds `glyph query exports` reports. A component is what Fast Refresh
// can swap. A function or a const is a value that is not a component. Every
// other kind is a type: erased, or a runtime companion (a record's validator,
// a union's variants) that does not decide whether the module is a boundary.
const VALUE_KINDS = new Set(["function", "const"]);
const COMPONENT_KIND = "component";

/**
 * @param {{ src?: string, out?: string }} [options]
 * @returns {import("vite").Plugin}
 */
export default function glyph(options = {}) {
  let root = process.cwd();
  let srcDir = "";
  let outDir = "";
  let isServe = false;
  let binary = "";
  /** @type {import("vite").Logger | undefined} */
  let logger;
  /** @type {import("node:child_process").ChildProcess | undefined} */
  let watcher;
  let refreshChecked = false;

  // Per emitted module (absolute path of the `.ts` under `out`).
  /** @type {Map<string, ModuleInfo>} */
  const modules = new Map();
  // The last bytes of each output file that Vite has been told about, so a
  // rebuild hands over only what changed and an error build, which removes the
  // failing module's output, hands over nothing.
  /** @type {Map<string, string>} */
  const delivered = new Map();
  /** @type {Map<string, { code: string, map: string | null }>} */
  const lastGood = new Map();
  const warned = new Set();
  /** @type {any} */
  let currentError = null;

  function log(level, msg) {
    if (logger) logger[level](`[glyph] ${msg}`, { timestamp: true });
    else console[level === "info" ? "log" : level](`[glyph] ${msg}`);
  }

  function isOutTs(file) {
    return file.startsWith(outDir + path.sep) && file.endsWith(".ts") && !file.endsWith(".d.ts");
  }

  return {
    name: PLUGIN,
    enforce: "pre",

    config(userConfig, env) {
      // The plugin hands changed output to Vite itself, after each build has
      // finished, so the dev server's file watcher must not race it on the
      // same files.
      if (env.command !== "serve") return;
      const base = path.resolve(userConfig.root ?? process.cwd());
      const out = path.resolve(base, options.out ?? "gen");
      return { server: { watch: { ignored: [out.split(path.sep).join("/") + "/**"] } } };
    },

    configResolved(config) {
      root = config.root;
      logger = config.logger;
      isServe = config.command === "serve";
      const src = options.src ?? defaultSrc(root);
      srcDir = path.resolve(root, src);
      outDir = path.resolve(root, options.out ?? "gen");
      binary = resolveGlyphBinary(root);
      if (isServe && !refreshChecked) {
        refreshChecked = true;
        const why = fastRefreshProblem(config.plugins, () => pluginReactVersion(root));
        if (why) log("warn", `Fast Refresh unavailable: ${why}; every edit reloads the page`);
      }
    },

    async configureServer(server) {
      const argv = ["build", rel(root, srcDir), "--out", rel(root, outDir), "--watch", "--json"];
      const child = spawn(binary, argv, { cwd: root, stdio: ["ignore", "pipe", "pipe"] });
      watcher = child;
      const stop = () => {
        if (watcher && watcher.exitCode === null) watcher.kill();
      };
      server.httpServer?.once("close", stop);
      process.once("exit", stop);

      // A page opened while the build is failing gets the overlay too.
      server.ws.on("connection", () => {
        if (currentError) server.ws.send({ type: "error", err: currentError });
      });

      let first = true;
      let resolveFirst;
      let rejectFirst;
      const firstReport = new Promise((res, rej) => {
        resolveFirst = res;
        rejectFirst = rej;
      });

      let queue = Promise.resolve();
      const parser = jsonStream((report) => {
        queue = queue
          .then(() => onReport(report, server, first))
          .catch((err) => log("error", `could not apply a build: ${err && err.stack ? err.stack : err}`))
          .then(() => {
            if (first) {
              first = false;
              resolveFirst();
            }
          });
      });
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", parser);
      child.stderr.setEncoding("utf8");
      child.stderr.on("data", (chunk) => {
        for (const line of chunk.split("\n")) {
          const text = line.trim();
          // The watch banner is repeated after every build; the report on
          // stdout already says what happened.
          if (text && !text.startsWith("glyph build: watching")) log("info", text);
        }
      });
      child.on("error", (err) => rejectFirst(err));
      child.on("exit", (code, signal) => {
        if (first) {
          rejectFirst(new Error(`glyph build --watch exited (${signal ?? code}) before its first build finished`));
        } else if (signal === null && code !== 0) {
          log("error", `glyph build --watch exited with ${code}`);
        }
      });

      // Vite waits for this, so the first page load already has `out` written.
      await firstReport;
    },

    async buildStart() {
      if (isServe) return;
      const argv = ["build", rel(root, srcDir), "--out", rel(root, outDir), "--json"];
      const { code, stdout, stderr } = await run(binary, argv, root);
      let report = null;
      jsonStream((r) => {
        report = r;
      })(stdout);
      if (code !== 0) {
        const lines = report ? diagnosticsOf(report).map((d) => formatDiagnostic(d, resolveDiagnosticFile)) : [];
        const detail = lines.length ? lines.join("\n") : (stderr || stdout).trim();
        this.error(`glyph build failed (exit ${code})\n${detail}`);
      }
    },

    load(id) {
      const file = cleanId(id);
      if (!isOutTs(file)) return null;
      let code;
      let mapText = null;
      try {
        code = fs.readFileSync(file, "utf8");
        mapText = readIfExists(file + ".map");
        lastGood.set(file, { code, map: mapText });
      } catch {
        // A build with errors removes the failing module's output. Until the
        // next clean build the page keeps the module it already had, and the
        // overlay says why it is stale.
        const kept = lastGood.get(file);
        if (!kept) return null;
        code = kept.code;
        mapText = kept.map;
      }
      code = code.replace(/\n\/\/# sourceMappingURL=[^\n]*\s*$/, "\n");
      const map = mapText ? rebaseMap(JSON.parse(mapText), file) : null;
      if (isServe) code += refreshTail(id, modules.get(file));
      return { code, map };
    },
  };

  // ---------------------------------------------------------------------

  /**
   * @typedef {{ components: string[], values: string[], types: Map<string, string> }} ModuleInfo
   */

  async function onReport(report, server, first) {
    const diags = diagnosticsOf(report);
    const errors = diags.filter((d) => d.severity === "error");
    for (const d of diags) {
      log(d.severity === "error" ? "error" : "warn", formatDiagnostic(d, resolveDiagnosticFile));
    }
    if (!report.ok) {
      const examples = report.examples && Array.isArray(report.examples.failures) ? report.examples.failures : [];
      currentError = overlayError(errors, examples, report);
      server.ws.send({ type: "error", err: currentError });
      return;
    }

    const hadError = currentError !== null;
    currentError = null;

    // What changed since Vite last saw this tree.
    const now = new Map();
    for (const file of walk(outDir)) now.set(file, hash(file));
    const changed = [];
    const added = [];
    const removed = [];
    for (const [file, h] of now) {
      const before = delivered.get(file);
      if (before === undefined) added.push(file);
      else if (before !== h) changed.push(file);
    }
    for (const file of delivered.keys()) if (!now.has(file)) removed.push(file);
    delivered.clear();
    for (const [file, h] of now) delivered.set(file, h);

    // The boundary rule and the refresh registration need each module's
    // exports before Vite asks for its code.
    const touchedTs = [...changed, ...added].filter((f) => isOutTs(f) && fs.existsSync(glyphSourceOf(f)));
    const before = new Map();
    for (const file of touchedTs) before.set(file, modules.get(file));
    for (const file of removed) modules.delete(file);
    await Promise.all(touchedTs.map(async (file) => modules.set(file, await exportsOf(file))));

    if (first) return;

    // A type whose shape changed leaves every importer holding the old
    // runtime companion (its validator, its variants), which Fast Refresh
    // never re-runs. Those edits reload the page.
    const reshaped = touchedTs.filter((file) => typesChanged(before.get(file), modules.get(file)));

    for (const file of touchedTs) {
      const info = modules.get(file);
      if (!info || !isRefreshModule(info) || isBoundary(info) || warned.has(file)) continue;
      warned.add(file);
      const glyphName = rel(srcDir, glyphSourceOf(file));
      log(
        "warn",
        `${glyphName} exports \`${info.values[0]}\`, which is not a component, so Fast Refresh reloads the page on every edit; move it to its own module`,
      );
    }

    if (reshaped.length) {
      for (const file of [...changed, ...added, ...removed]) server.moduleGraph.onFileChange(file);
      const names = reshaped.map((f) => rel(srcDir, glyphSourceOf(f))).join(", ");
      log("info", `a type exported by ${names} changed shape; reloading the page`);
      server.ws.send({ type: "full-reload", path: "*" });
      return;
    }

    for (const file of removed) server.watcher.emit("unlink", file);
    for (const file of added) server.watcher.emit("add", file);
    for (const file of changed) server.watcher.emit("change", file);

    // A fix that restores the bytes Vite already has changes no file, and
    // Vite clears the overlay only on an update. An empty one clears it.
    if (hadError && changed.length + added.length + removed.length === 0) {
      server.ws.send({ type: "update", updates: [] });
    }
  }

  async function exportsOf(tsFile) {
    const glyphFile = glyphSourceOf(tsFile);
    const module = rel(srcDir, glyphFile).replace(/\\/g, "/").replace(/\.glyph$/, "");
    const argv = ["query", "exports", "--module", module, "--path", rel(root, glyphFile)];
    const { code, stdout, stderr } = await run(binary, argv, root);
    const info = { components: [], values: [], types: new Map() };
    if (code !== 0) {
      log("warn", `could not read the exports of ${module}: ${(stderr || stdout).trim()}`);
      return info;
    }
    let answer;
    try {
      answer = JSON.parse(stdout);
    } catch {
      return info;
    }
    for (const e of answer.exports ?? []) {
      if (e.kind === COMPONENT_KIND) info.components.push(e.name);
      else if (VALUE_KINDS.has(e.kind)) info.values.push(e.name);
      else info.types.set(e.name, `${e.kind} ${e.signature ?? ""}`);
    }
    return info;
  }

  function glyphSourceOf(tsFile) {
    return path.join(srcDir, path.relative(outDir, tsFile)).replace(/\.ts$/, ".glyph");
  }

  function resolveDiagnosticFile(file) {
    if (!file) return null;
    if (path.isAbsolute(file)) return file;
    for (const base of [srcDir, root]) {
      const candidate = path.resolve(base, file);
      if (fs.existsSync(candidate)) return candidate;
    }
    return path.resolve(srcDir, file);
  }

  function overlayError(errors, exampleFailures, report) {
    const first = errors[0];
    const rest = errors.slice(1).map((d) => formatDiagnostic(d, resolveDiagnosticFile));
    if (!first) {
      const why = exampleFailures.map((f) => f.message ?? JSON.stringify(f)).join("\n");
      const message =
        report.tsc === "not-found"
          ? "glyph build could not run tsc, which is not on PATH. Install TypeScript in this project: npm install -D typescript"
          : `glyph build failed${report.tsc && report.tsc !== "passed" && report.tsc !== "not-run" ? ` (tsc: ${report.tsc})` : ""}`;
      return { plugin: PLUGIN, message, stack: why };
    }
    const file = resolveDiagnosticFile(first.file);
    const start = first.range && first.range.start;
    const err = {
      plugin: PLUGIN,
      id: file ?? undefined,
      message: `${first.code ? first.code + ": " : ""}${first.message}${first.help ? "\n" + first.help : ""}`,
      stack: rest.length ? `${rest.length} more:\n${rest.join("\n")}` : "",
    };
    if (file && start) {
      err.loc = { file, line: start.line, column: start.col };
      err.frame = codeFrame(file, start.line, start.col);
    }
    return err;
  }

  function rebaseMap(map, tsFile) {
    // A map's `sources` are relative to the map. Where an entry names no file
    // that exists there, it is read as the `.glyph` source beside the module
    // in `src`, which is the file the map was written from.
    const dir = path.dirname(tsFile);
    map.sources = (map.sources ?? []).map((s) => {
      const direct = path.resolve(dir, s);
      if (fs.existsSync(direct)) return direct;
      const own = glyphSourceOf(tsFile);
      return path.basename(own) === path.basename(s) ? own : direct;
    });
    map.sourceRoot = undefined;
    return map;
  }
}

/** A module Fast Refresh treats as React's: it exports a component. */
function isRefreshModule(info) {
  return info.components.length > 0;
}

/** Every exported value is a component. Types do not count. */
function isBoundary(info) {
  return info.components.length > 0 && info.values.length === 0;
}

function typesChanged(before, after) {
  if (!before || !after) return false;
  if (before.types.size !== after.types.size) return true;
  for (const [name, sig] of after.types) if (before.types.get(name) !== sig) return true;
  return false;
}

/**
 * Dev-only code appended to an emitted module (appended, so the source map's
 * lines stay put). Both halves rely on `@vitejs/plugin-react` 4.x internals,
 * which is why `fastRefreshProblem` checks the major and the nightly CI job
 * runs against the newest 4.x and `@latest`.
 *
 * `@vitejs/plugin-react` gives a `.ts` module Fast Refresh only when it
 * imports React's JSX runtime. Emitted components call `React.createElement`,
 * so a module that exports one gets the runtime's import (it has no side
 * effects), and plugin-react registers its components as it would a `.tsx`.
 *
 * A type's runtime companion is a new object on every evaluation, which
 * plugin-react would read as a changed non-component export and give up on the
 * module. The companions are named through its
 * `__getReactRefreshIgnoredExports` hook, so they do not count, which is the
 * boundary rule: a module is a boundary when every exported value is a
 * component. A companion whose type changed shape reloads the page instead
 * (see `typesChanged`).
 */
function refreshTail(id, info) {
  if (!info || !isRefreshModule(info)) return "";
  const ignored = JSON.stringify([...info.types.keys()]);
  return `
import "react/jsx-runtime";
if (import.meta.hot) {
  const g = globalThis;
  const table = (g.__glyphRefreshIgnored ??= new Map());
  table.set(${JSON.stringify(id)}, ${ignored});
  if (!g.__glyphRefreshHooked) {
    g.__glyphRefreshHooked = true;
    const previous = g.__getReactRefreshIgnoredExports;
    g.__getReactRefreshIgnoredExports = (ctx) => [...(table.get(ctx.id) ?? []), ...(previous ? previous(ctx) : [])];
  }
}
`;
}

/** The project's compiler binary, through its own launcher's resolver. */
function resolveGlyphBinary(root) {
  const req = createRequire(path.join(root, "package.json"));
  let manifest;
  try {
    manifest = req.resolve("@glyphlang/glyph/package.json");
  } catch {
    throw new Error(
      "@glyphlang/vite-plugin: this project does not have @glyphlang/glyph installed. " +
        "Install it beside the plugin: npm install -D --save-exact @glyphlang/glyph",
    );
  }
  const glyphReq = createRequire(manifest);
  const { resolveBinary } = glyphReq("./bin/resolve.js");
  const binary = resolveBinary({ resolve: (p) => glyphReq.resolve(p) });
  checkGlyphVersion(ownVersion(), JSON.parse(fs.readFileSync(manifest, "utf8")).version);
  return binary;
}

function ownVersion() {
  return JSON.parse(fs.readFileSync(new URL("./package.json", import.meta.url), "utf8")).version;
}

/**
 * The plugin reads `glyph build --watch --json` reports and `glyph query
 * exports` output, and neither protocol is versioned. Only the pair released
 * together is tested, and a mismatched pair could read a changed report as
 * "no diagnostics" and leave a broken build looking clean. So a mismatch stops
 * the dev server and `vite build`, which is what a throw from `configResolved`
 * does. The peer pin says the same, but pnpm and `--legacy-peer-deps` skip it.
 */
export function checkGlyphVersion(ours, theirs) {
  if (ours === theirs) return;
  throw new Error(
    `@glyphlang/vite-plugin ${ours} cannot run @glyphlang/glyph ${theirs}. ` +
      "The two are released together and read each other's output; install the same version of both: " +
      `npm install -D --save-exact @glyphlang/glyph@${ours} @glyphlang/vite-plugin@${ours}`,
  );
}

/**
 * Why `@vitejs/plugin-react` cannot give Glyph modules Fast Refresh, or null
 * when it can. The plugin leans on two plugin-react 4.x internals (see
 * `refreshTail`), so it needs plugin-react in the config, after `glyph()`, at
 * major 4. `readVersion` returns the installed version, or null when it cannot
 * be found.
 *
 * @param {readonly { name: string }[]} plugins Vite's resolved plugins.
 * @param {() => string | null} readVersion
 * @returns {string | null}
 */
export function fastRefreshProblem(plugins, readVersion) {
  const names = plugins.map((p) => p && p.name);
  const ours = names.indexOf(PLUGIN);
  const react = names.findIndex((n) => n === "vite:react-babel" || n === "vite:react-refresh");
  if (react < 0) return "@vitejs/plugin-react is not in the Vite config's plugins; add react() after glyph()";
  if (ours >= 0 && react < ours) return "@vitejs/plugin-react comes before glyph() in plugins; put glyph() first";
  const version = readVersion();
  if (!version) return "could not find the installed @vitejs/plugin-react version, and only 4.x is supported";
  const major = Number(version.split(".")[0]);
  if (major !== 4) return `@vitejs/plugin-react ${version} is installed, and only 4.x is supported`;
  return null;
}

/** The version of the `@vitejs/plugin-react` the project resolves, or null. */
function pluginReactVersion(root) {
  const req = createRequire(path.join(root, "package.json"));
  let entry;
  try {
    entry = req.resolve("@vitejs/plugin-react");
  } catch {
    return null;
  }
  // Its `exports` do not include package.json, so walk up from the entry.
  for (let dir = path.dirname(entry); dir !== path.dirname(dir); dir = path.dirname(dir)) {
    const manifest = path.join(dir, "package.json");
    try {
      const pkg = JSON.parse(fs.readFileSync(manifest, "utf8"));
      if (pkg.name === "@vitejs/plugin-react") return typeof pkg.version === "string" ? pkg.version : null;
    } catch {
      // No manifest at this level.
    }
  }
  return null;
}

/** `glyph.src` from package.json, else `src/` if it exists, else the root: the compiler's own rule. */
function defaultSrc(root) {
  try {
    const manifest = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
    if (manifest.glyph && typeof manifest.glyph.src === "string") return manifest.glyph.src;
  } catch {
    // No manifest, or one that does not parse: fall through to the convention.
  }
  return fs.existsSync(path.join(root, "src")) && fs.statSync(path.join(root, "src")).isDirectory() ? "src" : ".";
}

function diagnosticsOf(report) {
  return Array.isArray(report.diagnostics) ? report.diagnostics : [];
}

function formatDiagnostic(d, resolve) {
  const file = d.file ? rel(process.cwd(), resolve(d.file) ?? d.file) : "";
  const at = d.range && d.range.start ? `:${d.range.start.line}:${d.range.start.col}` : "";
  return `${file}${at} ${d.severity}${d.code ? ` ${d.code}` : ""}: ${d.message}`;
}

function codeFrame(file, line, col) {
  let lines;
  try {
    lines = fs.readFileSync(file, "utf8").split("\n");
  } catch {
    return undefined;
  }
  const from = Math.max(1, line - 2);
  const to = Math.min(lines.length, line + 2);
  const width = String(to).length;
  const out = [];
  for (let n = from; n <= to; n++) {
    out.push(`${n === line ? ">" : " "} ${String(n).padStart(width)} | ${lines[n - 1]}`);
    if (n === line) out.push(`  ${" ".repeat(width)} | ${" ".repeat(Math.max(0, col - 1))}^`);
  }
  return out.join("\n");
}

/**
 * Split a stream of concatenated JSON objects (each build prints one, pretty
 * printed over many lines) and call `onObject` with each.
 */
export function jsonStream(onObject) {
  let buf = "";
  let depth = 0;
  let inString = false;
  let escaped = false;
  let start = -1;
  return (chunk) => {
    let i = buf.length;
    buf += chunk;
    for (; i < buf.length; i++) {
      const c = buf[i];
      if (inString) {
        if (escaped) escaped = false;
        else if (c === "\\") escaped = true;
        else if (c === '"') inString = false;
        continue;
      }
      if (c === '"') inString = true;
      else if (c === "{") {
        if (depth === 0) start = i;
        depth++;
      } else if (c === "}") {
        depth--;
        if (depth === 0 && start >= 0) {
          const text = buf.slice(start, i + 1);
          buf = buf.slice(i + 1);
          i = -1;
          start = -1;
          let value;
          try {
            value = JSON.parse(text);
          } catch {
            continue;
          }
          onObject(value);
        }
      }
    }
    if (depth === 0 && start < 0) buf = "";
  };
}

function run(binary, argv, cwd) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, argv, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (d) => (stdout += d));
    child.stderr.setEncoding("utf8").on("data", (d) => (stderr += d));
    child.on("error", reject);
    child.on("close", (code) => resolve({ code: code ?? 1, stdout, stderr }));
  });
}

function* walk(dir) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const e of entries) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (e.isFile()) yield p;
  }
}

function hash(file) {
  try {
    return crypto.createHash("sha1").update(fs.readFileSync(file)).digest("hex");
  } catch {
    return "";
  }
}

function readIfExists(file) {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return null;
  }
}

function cleanId(id) {
  return path.normalize(id.replace(/[?#].*$/, ""));
}

function rel(from, to) {
  return path.relative(from, to) || ".";
}
