// The checks the plugin makes when Vite resolves its config: the compiler it
// runs must be the version it was released with, and @vitejs/plugin-react must
// be there, after glyph(), at major 4, or Fast Refresh cannot work.
//
// Fixtures go under test/.run, so a fixture resolves this harness's Vite and
// plugin-react the way a project resolves its own.
import { test, after } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build, createServer } from "vite";
import react from "@vitejs/plugin-react";
import glyph, { checkGlyphVersion, fastRefreshProblem } from "../index.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../..");
const pluginVersion = JSON.parse(fs.readFileSync(path.join(here, "../package.json"), "utf8")).version;

// The binary is never run here; the resolver only has to find a path.
process.env.GLYPH_BINARY = process.execPath;

const run = path.join(here, ".run");
fs.mkdirSync(run, { recursive: true });
const made = [];
after(() => {
  for (const dir of made) fs.rmSync(dir, { recursive: true, force: true });
});

/** A project whose installed @glyphlang/glyph is the repository's launcher, at `version`. */
function project(version) {
  const dir = fs.mkdtempSync(path.join(run, "config-"));
  made.push(dir);
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", private: true }));
  fs.writeFileSync(path.join(dir, "index.html"), "<!doctype html>\n");
  const pkg = path.join(dir, "node_modules/@glyphlang/glyph");
  fs.mkdirSync(path.join(pkg, "bin"), { recursive: true });
  const manifest = JSON.parse(fs.readFileSync(path.join(repo, "npm/glyph/package.json"), "utf8"));
  manifest.version = version;
  fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify(manifest));
  fs.copyFileSync(path.join(repo, "npm/glyph/bin/resolve.js"), path.join(pkg, "bin/resolve.js"));
  return dir;
}

// No config file, and an inline PostCSS config so Vite starts no search that
// outlives the test.
const inline = { configFile: false, logLevel: "silent", css: { postcss: {} } };

function logger() {
  const lines = [];
  const push = (level) => (msg) => lines.push(`${level} ${msg}`);
  return { lines, info: push("info"), warn: push("warn"), error: push("error") };
}

function resolved(root, plugins, log, command = "serve") {
  return { root, command, logger: log, plugins };
}

test("a compiler at another version stops vite build", async () => {
  const root = project("0.0.1");
  await assert.rejects(
    build({ root, ...inline, plugins: [glyph()] }),
    new RegExp(`@glyphlang/vite-plugin ${pluginVersion.replace(/\./g, "\\.")} cannot run @glyphlang/glyph 0\\.0\\.1`),
  );
});

test("a compiler at another version stops the dev server", async () => {
  const root = project("0.0.1");
  await assert.rejects(
    createServer({ root, ...inline, plugins: [glyph()] }),
    /cannot run @glyphlang\/glyph 0\.0\.1/,
  );
});

test("the version check names both versions and the fix", () => {
  assert.doesNotThrow(() => checkGlyphVersion("0.1.2", "0.1.2"));
  assert.throws(() => checkGlyphVersion("0.1.2", "0.1.3"), (err) => {
    assert.match(err.message, /@glyphlang\/vite-plugin 0\.1\.2 cannot run @glyphlang\/glyph 0\.1\.3/);
    assert.match(err.message, /npm install -D --save-exact @glyphlang\/glyph@0\.1\.2 @glyphlang\/vite-plugin@0\.1\.2/);
    return true;
  });
});

test("glyph() then react() at 4.x: no warning", () => {
  const root = project(pluginVersion);
  const log = logger();
  const ours = glyph();
  ours.configResolved(resolved(root, [ours, ...react()], log));
  assert.deepEqual(log.lines, []);
});

test("no plugin-react: warned once, however often the config resolves", () => {
  const root = project(pluginVersion);
  const log = logger();
  const ours = glyph();
  ours.configResolved(resolved(root, [ours], log));
  ours.configResolved(resolved(root, [ours], log));
  assert.equal(log.lines.length, 1);
  assert.match(
    log.lines[0],
    /^warn \[glyph\] Fast Refresh unavailable: @vitejs\/plugin-react is not in the Vite config's plugins; add react\(\) after glyph\(\); every edit reloads the page$/,
  );
});

test("react() before glyph(): warned", () => {
  const root = project(pluginVersion);
  const log = logger();
  const ours = glyph();
  ours.configResolved(resolved(root, [...react(), ours], log));
  assert.equal(log.lines.length, 1);
  assert.match(log.lines[0], /Fast Refresh unavailable: @vitejs\/plugin-react comes before glyph\(\) in plugins; put glyph\(\) first; every edit reloads the page/);
});

test("vite build does not warn about Fast Refresh", () => {
  const root = project(pluginVersion);
  const log = logger();
  const ours = glyph();
  ours.configResolved(resolved(root, [ours], log, "build"));
  assert.deepEqual(log.lines, []);
});

test("plugin-react at another major, or not found", () => {
  const plugins = [{ name: "glyph" }, { name: "vite:react-babel" }, { name: "vite:react-refresh" }];
  assert.equal(fastRefreshProblem(plugins, () => "4.3.4"), null);
  assert.equal(fastRefreshProblem(plugins, () => "4.7.0"), null);
  assert.equal(
    fastRefreshProblem(plugins, () => "5.0.0"),
    "@vitejs/plugin-react 5.0.0 is installed, and only 4.x is supported",
  );
  assert.equal(
    fastRefreshProblem(plugins, () => null),
    "could not find the installed @vitejs/plugin-react version, and only 4.x is supported",
  );
});
