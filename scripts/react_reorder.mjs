// Loads the reorder fixture in headless Chromium, tags every list node with
// the text it shows, reverses the lists, and checks that each node still
// shows the text it was tagged with: React moved the keyed nodes instead of
// rewriting them in place. Prints one line per check and exits 1 on any
// failure or any console warning. Run by check_todo_dev_render.py; the URL is
// the first argument.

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
await page.waitForSelector("dd");

const tag = () =>
  page.$$eval("li, dt, dd", (els) => els.forEach((e) => { e.dataset.was = e.textContent; }));
const read = () =>
  page.$$eval("li, dt, dd", (els) => els.map((e) => [e.tagName.toLowerCase(), e.textContent, e.dataset.was ?? null]));

await tag();
await page.click("button");
await page.waitForFunction(() => document.querySelector("li")?.textContent === "c");
const after = await read();
const failures = [];
const order = after.filter(([t]) => t === "li").map(([, text]) => text).join("");
if (order !== "cba") failures.push(`list order after the flip is ${order}, not cba`);
for (const [t, text, was] of after) {
  if (was !== text) failures.push(`a <${t}> showing ${text} was the node that showed ${was}`);
}
for (const line of seen) failures.push(line);
for (const f of failures) console.log(`FAIL ${f}`);
console.log(`reorder: ${after.length} nodes checked, ${failures.length} failures`);
await browser.close();
process.exit(failures.length === 0 ? 0 : 1);
