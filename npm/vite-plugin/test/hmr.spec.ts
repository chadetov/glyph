// The acceptance test for @glyphlang/vite-plugin.
//
// The fixture is examples/apps/todo on the `gen/` layout, copied to a scratch
// directory under test/.run so the edits never touch the repository. Vite's dev
// server runs it with this plugin and @vitejs/plugin-react, and headless
// Chromium drives the page:
//
//   1. start `vite` with both plugins;
//   2. click the counter to 2;
//   3. edit Counter's button label in app.glyph;
//   4. the new label shows, the counter still reads 2, and the page fired no
//      `load` event after the first (Fast Refresh, not a reload);
//   5. edit a module that is not a Fast Refresh boundary: exactly one reload,
//      and the plugin's warning naming the export that is not a component;
//   6. introduce a type error: the overlay shows `app.glyph:<line>`; fix it and
//      the overlay clears.
//
// The compiler is the one GLYPH_BINARY names, else the release build in this
// repository; it runs through the repository's own launcher package, the way a
// project's installed @glyphlang/glyph runs it.

import { test, expect, type Page } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../..");
const todo = path.join(repo, "examples/apps/todo");
const binary =
  process.env.GLYPH_BINARY ??
  path.join(repo, "glyph-compiler/target/release", process.platform === "win32" ? "glyph.exe" : "glyph");

let dir = "";
let vite: ChildProcess | undefined;
let viteLog = "";
let port = 0;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function edit(file: string, from: string, to: string) {
  const p = path.join(dir, file);
  const text = fs.readFileSync(p, "utf8");
  if (!text.includes(from)) throw new Error(`${file} does not contain ${JSON.stringify(from)}`);
  fs.writeFileSync(p, text.replace(from, to));
}

async function until(what: string, check: () => boolean | Promise<boolean>, ms = 60_000) {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(200);
  }
  throw new Error(`timed out waiting for ${what}\n--- vite output ---\n${viteLog}`);
}

test.beforeAll(async () => {
  if (!fs.existsSync(binary)) {
    throw new Error(`no glyph binary at ${binary}; build it (cargo build --release) or set GLYPH_BINARY`);
  }
  const run = path.join(here, ".run");
  fs.mkdirSync(run, { recursive: true });
  dir = fs.mkdtempSync(path.join(run, "todo-"));
  for (const f of ["app.glyph", "main.glyph", "index.html", "package.json"]) {
    fs.copyFileSync(path.join(todo, f), path.join(dir, f));
  }

  // The entry module also exports a component, so it is a React module that
  // is not a Fast Refresh boundary: `main` is a value that is not a component.
  edit(
    "main.glyph",
    "pub fn main() -> void {",
    "pub component Root() {\n  return <App />\n}\n\npub fn main() -> void {",
  );
  edit("main.glyph", "createRoot(root).render(<App />)", "createRoot(root).render(<Root />)");

  // The project's installed compiler is the repository's launcher package,
  // pointed at the binary under test.
  const scope = path.join(dir, "node_modules/@glyphlang");
  fs.mkdirSync(scope, { recursive: true });
  fs.symlinkSync(path.join(repo, "npm/glyph"), path.join(scope, "glyph"), "dir");

  const plugin = path.join(repo, "npm/vite-plugin/index.js");
  fs.writeFileSync(
    path.join(dir, "vite.config.js"),
    `import glyph from ${JSON.stringify(plugin)};\n` +
      `import react from "@vitejs/plugin-react";\n` +
      `export default { plugins: [glyph(), react()], server: { host: "127.0.0.1" }, clearScreen: false };\n`,
  );

  port = 5600 + (process.pid % 300);
  const viteBin = path.join(here, "node_modules/vite/bin/vite.js");
  vite = spawn(process.execPath, [viteBin, "--port", String(port), "--strictPort"], {
    cwd: dir,
    env: { ...process.env, GLYPH_BINARY: binary, NO_COLOR: "1", FORCE_COLOR: "0" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  vite.stdout!.setEncoding("utf8").on("data", (d: string) => (viteLog += d));
  vite.stderr!.setEncoding("utf8").on("data", (d: string) => (viteLog += d));
  await until("vite to start", () => viteLog.includes("ready in"), 180_000);
});

test.afterAll(async () => {
  if (vite && vite.exitCode === null) {
    vite.kill();
    await new Promise((r) => vite!.once("exit", r));
  }
  if (dir && !process.env.GLYPH_KEEP_FIXTURE) fs.rmSync(dir, { recursive: true, force: true });
});

async function overlayFile(page: Page): Promise<string | null> {
  return page.evaluate(() => {
    const overlay = document.querySelector("vite-error-overlay");
    return overlay ? (overlay.shadowRoot?.querySelector(".file")?.textContent ?? "") : null;
  });
}

test("Fast Refresh, the boundary warning and the overlay", async ({ page }) => {
  let loads = 0;
  page.on("load", () => loads++);

  // 1 and 2.
  await page.goto(`http://127.0.0.1:${port}/`);
  const count = page.locator(".counter span");
  const plus = page.locator(".counter button").nth(1);
  await expect(count).toHaveText("0");
  await plus.click();
  await plus.click();
  await expect(count).toHaveText("2");
  expect(loads).toBe(1);

  // 3 and 4.
  edit("app.glyph", "}}>+</button>", "}}>add one</button>");
  await expect(plus).toHaveText("add one", { timeout: 60_000 });
  await expect(count).toHaveText("2");
  await sleep(1500);
  expect(loads, "a component edit must not reload the page").toBe(1);

  // 5.
  edit("main.glyph", "the page has no #root element", "no #root element on this page");
  await until("the page to reload once", () => loads === 2);
  await sleep(3000);
  expect(loads, "a non-boundary edit reloads the page exactly once").toBe(2);
  expect(viteLog).toContain(
    "main.glyph exports `main`, which is not a component, so Fast Refresh reloads the page on every edit; move it to its own module",
  );

  // 6.
  edit("app.glyph", "let left = remaining(todos)", "let left: string = remaining(todos)");
  const line =
    fs
      .readFileSync(path.join(dir, "app.glyph"), "utf8")
      .split("\n")
      .findIndex((l) => l.includes("let left: string")) + 1;
  await until("the overlay to show app.glyph", async () => (await overlayFile(page))?.includes(`app.glyph:${line}:`) ?? false);
  edit("app.glyph", "let left: string = remaining(todos)", "let left = remaining(todos)");
  await until("the overlay to clear", async () => (await overlayFile(page)) === null);
  await expect(count).toBeVisible();
});
