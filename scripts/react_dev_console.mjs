// Loads a page in headless Chromium and prints every console error and
// warning React's development build raised while rendering it, one JSON
// string per line. Run by check_todo_dev_render.py for its negative control;
// the URL is the first argument. Playwright comes from the todo app's own
// node_modules, so the version is the one its lockfile pins.

import { createRequire } from "node:module";

const url = process.argv[2];
const app = new URL("../examples/apps/todo/package.json", import.meta.url);
const { chromium } = createRequire(app)("playwright");

const browser = await chromium.launch();
const page = await browser.newPage();
const seen = [];
page.on("pageerror", (e) => seen.push(`pageerror: ${e.message}`));
page.on("console", (m) => {
  if (m.type() === "error" || m.type() === "warning") seen.push(`${m.type()}: ${m.text()}`);
});
await page.goto(url);
await page.waitForSelector("li");
await page.waitForTimeout(200);
for (const line of seen) console.log(JSON.stringify(line));
await browser.close();
