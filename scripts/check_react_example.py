#!/usr/bin/env python3
"""Check the React example and the todo app against React's own declarations,
on React 18 and on React 19.

`examples/03_react_component.glyph` is the example a reader opens to see how
Glyph writes a React component. It used to be checked only against
`examples/.types/glyph-externals.d.ts`, a stub that declared `use_state`,
`use_effect` and `use_memo` with a `{ value, set }` shape React has never had,
so the example compiled in CI and drew TS2724 three times in a real project
(G271). The stub is still what lets the examples tree build without React
installed, which means it can drift from React again without anything failing.

This gate puts the example, and then the todo app's two modules, in a
throwaway project and runs `glyph check` with `tsc` in the loop, once per
React major:

  - React 19 from `examples/apps/todo/node_modules`, the todo app's own tree,
    which CI installs from that app's committed lockfile.
  - React 18 from `scripts/fixtures/react18/node_modules`, which CI installs
    from that fixture's committed lockfile. The todo app moved to React 19, and
    this is the build that keeps a whole Glyph React app checked end to end
    against React 18 and its types.

A hook the code calls that React does not have, or a call shaped the way React
does not accept, fails here.

It needs both trees: run `npm ci` in `examples/apps/todo` and in
`scripts/fixtures/react18` first. A missing tree is a failure, never a skip,
because a gate that passes when it cannot look has proved nothing.
"""

from __future__ import annotations

import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

import glyph_bin

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXAMPLE = ROOT / "examples" / "03_react_component.glyph"
TODO = ROOT / "examples" / "apps" / "todo"
TREES = [
    ("React 19", TODO / "node_modules", "examples/apps/todo"),
    ("React 18", ROOT / "scripts" / "fixtures" / "react18" / "node_modules", "scripts/fixtures/react18"),
]


def module_of(source: str) -> str | None:
    return next(
        (line.split()[1] for line in source.splitlines() if line.startswith("module ")),
        None,
    )


def check(glyph: pathlib.Path, modules: pathlib.Path, files: list[pathlib.Path]) -> tuple[bool, str]:
    """`glyph check` with `tsc` over `files` in a project whose node_modules is
    `modules`. Each file is written under its module's path."""
    with tempfile.TemporaryDirectory(prefix="glyph-react-example-") as tmp:
        project = pathlib.Path(tmp)
        (project / "package.json").write_text(
            '{ "name": "react-example", "private": true, "type": "module", "glyph": {} }\n'
        )
        (project / "node_modules").symlink_to(modules, target_is_directory=True)
        for f in files:
            module = module_of(f.read_text())
            if module is None:
                return False, f"{f.relative_to(ROOT)} declares no module"
            target = project / f"{module}.glyph"
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, target)
        run = subprocess.run(
            [str(glyph), "check", "."],
            cwd=project,
            capture_output=True,
            text=True,
        )
    out = run.stdout + run.stderr
    return run.returncode == 0 and "tsc --strict passed" in out, out


def main() -> int:
    glyph = glyph_bin.resolve()
    targets = [
        (EXAMPLE.relative_to(ROOT), [EXAMPLE]),
        ("examples/apps/todo", [TODO / "app.glyph", TODO / "main.glyph"]),
    ]
    failed = False
    for major, modules, where in TREES:
        types = modules / "@types" / "react" / "package.json"
        if not types.is_file():
            print(f"react example FAIL: {where}/node_modules has no @types/react; run `npm ci` in {where} first")
            return 1
        installed = json.loads(types.read_text())["version"]
        for label, files in targets:
            ok, out = check(glyph, modules, files)
            if ok:
                print(f"react example OK: {label} passes tsc --strict against {major} (@types/react {installed})")
            else:
                failed = True
                print(f"react example FAIL: {label} against {major} (@types/react {installed}):")
                print(out)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
