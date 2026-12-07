#!/usr/bin/env python3
"""Render the todo app with React's development build and fail on any warning.

`check_todo_renders.py` bundles the app for production, and production React
prints no warnings at all: not the missing-`key` warning, not a props or a
nesting warning. So it passes whatever the emitter does to the shape of an
element, which is the thing D86 changed. Every element is now written the way
TypeScript's `react-jsx` transform writes it, children inside the props object
and two or more written children through `jsxs`, and React's development
build is the only thing that says whether it reads that the way it should
(record 209).

This gate runs beside the production one, not instead of it:

  1. The todo app, built with the compiler under test, bundled by Vite in
     development mode, driven by the same Playwright script as the production
     check (`scripts/todo_render.mjs`). That script fails on any console error
     or warning, so a React warning of any kind fails this gate.
  2. A negative control, `scripts/fixtures/react-keyless`: a `<for>` whose items
     carry no `key`, built and bundled the same way. It must draw React's
     key warning. Without it, a clean run of step 1 could mean the check is
     blind, which is what the production build is.
  3. A reorder case, `scripts/fixtures/react-reorder`: two keyed lists, one
     whose `<for>` body is one element and one whose body is two (a keyed
     Fragment, G709). `scripts/react_reorder.mjs` tags each node, reverses the
     lists and requires every node to keep the text it was tagged with, so a
     key that never reached React fails it.

It needs `examples/apps/todo/node_modules` (`npm ci` there) and Chromium for
that Playwright (`npx playwright install chromium` there). A missing piece is a
failure, never a skip. Both bundles are written under the app's `dist/`, so
Vite resolves React from the app's own `node_modules`.
"""

from __future__ import annotations

import json
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import time
import urllib.request

import glyph_bin

ROOT = pathlib.Path(__file__).resolve().parent.parent
APP = ROOT / "examples" / "apps" / "todo"
DRIVER = ROOT / "scripts" / "todo_render.mjs"
CONSOLE = ROOT / "scripts" / "react_dev_console.mjs"
KEYLESS = ROOT / "scripts" / "fixtures" / "react-keyless"
REORDER = ROOT / "scripts" / "fixtures" / "react-reorder"
REORDER_DRIVER = ROOT / "scripts" / "react_reorder.mjs"
DEV_ENV = {**os.environ, "NODE_ENV": "development"}


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def run(cmd: list[str], cwd: pathlib.Path) -> bool:
    done = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, env=DEV_ENV)
    if done.returncode != 0:
        print(f"todo dev render FAIL: {' '.join(cmd)} exited {done.returncode}")
        print(done.stdout + done.stderr)
        return False
    return True


def bundle(root: pathlib.Path, out: pathlib.Path) -> bool:
    """A development-mode Vite bundle of the page at `root/index.html`."""
    return run(
        ["npx", "vite", "build", str(root), "--mode", "development",
         "--outDir", str(out), "--emptyOutDir", "--logLevel", "error"],
        APP,
    )


def serve_and(web: pathlib.Path, script: pathlib.Path) -> subprocess.CompletedProcess | None:
    port = free_port()
    server = subprocess.Popen(
        ["npx", "vite", "preview", "--outDir", str(web), "--host", "127.0.0.1", "--port", str(port), "--strictPort"],
        cwd=APP,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    url = f"http://127.0.0.1:{port}/"
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(url, timeout=1)
                break
            except OSError:
                time.sleep(0.2)
        else:
            print(f"todo dev render FAIL: vite preview never answered on {url}")
            return None
        return subprocess.run(["node", str(script), url], capture_output=True, text=True)
    finally:
        os.killpg(server.pid, 15)
        server.wait()


def render() -> int:
    if not (APP / "node_modules" / "playwright").is_dir():
        print("todo dev render FAIL: examples/apps/todo has no playwright; run `npm ci` there first")
        return 1
    glyph = glyph_bin.resolve()
    dist = APP / "dist"
    shutil.rmtree(dist, ignore_errors=True)
    shutil.rmtree(APP / "gen", ignore_errors=True)

    # 1. The todo app, under React's development build. Its page imports
    # `./gen/main.ts`, the layout `check_todo_renders.py` builds too.
    if not run([str(glyph), "build", ".", "--out", "gen"], APP):
        return 1
    if not bundle(APP, dist / "web-dev"):
        return 1
    drive = serve_and(dist / "web-dev", DRIVER)
    if drive is None:
        return 1
    out = drive.stdout + drive.stderr
    if drive.returncode != 0:
        print("todo dev render FAIL: examples/apps/todo under development React:")
        print(out)
        return 1
    checks = sum(1 for line in out.splitlines() if line.startswith("ok  "))

    # 2. The negative control must draw the key warning.
    control = dist / "keyless"
    shutil.copytree(KEYLESS, control)
    if not run([str(glyph), "build", ".", "--out", "gen"], control):
        return 1
    if not bundle(control, dist / "keyless-web"):
        return 1
    seen = serve_and(dist / "keyless-web", CONSOLE)
    if seen is None:
        return 1
    if seen.returncode != 0:
        print("todo dev render FAIL: the keyless control did not render:")
        print(seen.stdout + seen.stderr)
        return 1
    messages = [json.loads(line) for line in seen.stdout.splitlines() if line.strip()]
    if not any("key" in m and "unique" in m for m in messages):
        print("todo dev render FAIL: the keyless control drew no key warning, so this check cannot see one.")
        print("console:", messages)
        return 1

    # 3. A keyed list reordered keeps each item's DOM nodes, for a `<for>`
    # body that is one element and for one that is two, which the emitter
    # groups in a keyed Fragment (G709).
    reorder = dist / "reorder"
    shutil.copytree(REORDER, reorder)
    if not run([str(glyph), "build", ".", "--out", "gen"], reorder):
        return 1
    if not bundle(reorder, dist / "reorder-web"):
        return 1
    moved = serve_and(dist / "reorder-web", REORDER_DRIVER)
    if moved is None:
        return 1
    if moved.returncode != 0:
        print("todo dev render FAIL: the reorder fixture did not keep its keyed nodes:")
        print(moved.stdout + moved.stderr)
        return 1

    print(
        f"todo dev render OK: examples/apps/todo passes {checks} checks under development React with no "
        f"console warning, the keyless control draws React's key warning, and a reordered keyed list "
        f"keeps its DOM nodes"
    )
    return 0


def main() -> int:
    # The build writes the app's TypeScript into `gen/`, the layout the page
    # imports. It is removed on the way out, whatever happened, so a later
    # `check_apps_are_glyph.py` does not read the compiler's output as
    # TypeScript an author wrote.
    try:
        return render()
    finally:
        shutil.rmtree(APP / "gen", ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
