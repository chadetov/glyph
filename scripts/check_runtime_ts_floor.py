#!/usr/bin/env python3
"""The bundled runtime must compile on the oldest TypeScript the docs support.

`docs/guide/getting-started.md` says the floor the emitted code and its runtime
need, compiled in your own project, is TypeScript 4.9. The runtime under
`glyph-compiler/runtime/` is copied into a user's build whenever a program
reaches it, and it is type-checked there with the user's own `typescript`. So a
runtime file that uses a newer TypeScript feature breaks every project on an
older one, with no user code involved.

It nearly happened. The first cut of 0.1.153's `std/record.ts` used
`NoInfer<K>`, a TypeScript 5.4 intrinsic, which would have broken every
project on TypeScript 4.9 to 5.3 that imported `std/record` (record 126).
Nothing checked the supported-version claim, and CI's own TypeScript 6
compiled it clean; a review found it before the release.

The check models both configurations of the tsconfig `glyph build` generates,
and both must pass under `typescript@4.9.5`:

  1. A project without `@types/node`. The build writes the runtime's own
     `glyph-node-shims.d.ts` beside the runtime, so this pass compiles the
     shims, `glyph-prelude.d.ts`, `glyph-bootstrap.ts`, `std/*.ts` and
     `internal/*.ts` with `"types": []` and `"typeRoots"` at an empty
     directory.
  2. A project with `@types/node`. The build writes `"types": ["node"]` and no
     shims, so this pass compiles the same files without the shims against an
     `@types/node`, with `"typeRoots"` at that install. The version is the one
     DefinitelyTyped publishes for TypeScript 4.9 (its `ts4.9` tag), pinned in
     `.github/ci-tools/package-lock.json` under the alias `types-node-ts4.9`.
     The current `@types/node` needs TypeScript 5.6 and does not parse under
     4.9, so a project on the floor has to use that one.
  3. A project that renders JSX. `internal/react.ts`, the element helpers
     (D86), is written only into such a build and imports React's types, so
     it is left out of the first two passes and compiled here twice: against
     the `@types/react` the todo app's lockfile pins (React 19), and against
     the one `scripts/fixtures/react18`'s lockfile pins (React 18).

  4. The `@types/react` matrix (records 224, G714). The helpers once imported
     `jsx` and `jsxs` from `react/jsx-runtime` and `JSX` from `react`, which
     `@types/react` did not declare before 18.2.59, so full `check` broke on
     lockfiles from late 2023 with the errors inside Glyph's own runtime file.
     This pass builds the todo app's full `check` against each `@types/react`
     in `REACT_TYPES` (16 and 17 at their latest, 18.2.8, 18.2.40, 18.2.58,
     the React 18 fixture's pinned tree, 19 at its latest, and the todo app's
     pinned 19), once with the
     compiler under test and once with the published `BASELINE`, the last
     release that emitted `React.createElement`. A version where the baseline
     passes and the build under test fails is a regression and fails the
     check. A version that fails under both is reported as pre-existing and
     does not.

Both passes set `types` and `typeRoots` explicitly. TypeScript before 6 loads
every `@types/*` it finds in an ancestor `node_modules`, so a check that left
them unset would pass on a machine with an `@types/node` in the home directory
and fail in CI (record 127). The gate writes its own tsconfig for each pass into
a cache directory outside the repo (`$XDG_CACHE_HOME/glyph`, else
`~/.cache/glyph`) and installs the two packages there. It needs the network the
first time.

Hard-fails (exit 1) when either pass reports an error, printing `tsc`'s output.
"""

from __future__ import annotations

import json
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
RUNTIME = ROOT / "glyph-compiler" / "runtime"
CI_LOCK = ROOT / ".github" / "ci-tools" / "package-lock.json"
TODO_LOCK = ROOT / "examples" / "apps" / "todo" / "package-lock.json"
# React 18 and its types, pinned as a pair. The todo app is on React 19, and
# installing its `@types/react` beside `@types/react-dom` 18 does not resolve.
REACT18 = ROOT / "scripts" / "fixtures" / "react18"
# Written into a build only when it renders an element; compiled in pass 3.
JSX_HELPERS = RUNTIME / "internal" / "react.ts"

# The floor `docs/guide/getting-started.md` states. Raising it is a decision
# about every downstream project, not a change to this number.
FLOOR = "4.9.5"

# The compiler flags a user's build checks the runtime with, apart from the
# two settings each pass decides.
OPTIONS = {
    "strict": True,
    "lib": ["es2022", "dom"],
    "skipLibCheck": True,
    "noEmit": True,
    "target": "es2022",
    "module": "es2022",
    "moduleResolution": "node",
}


def cache_root() -> pathlib.Path:
    base = os.environ.get("XDG_CACHE_HOME") or str(pathlib.Path.home() / ".cache")
    return pathlib.Path(base) / "glyph" / "runtime-ts-floor"


# The `@types/node` for TypeScript 4.9, pinned in the CI lockfile under an
# alias so it is not an `@types` package anything else in CI would load.
TYPES_NODE_ALIAS = "types-node-ts4.9"


def pinned_types_node() -> str | None:
    lock = json.loads(CI_LOCK.read_text())
    entry = lock.get("packages", {}).get(f"node_modules/{TYPES_NODE_ALIAS}")
    if not entry or entry.get("name") != "@types/node":
        return None
    return entry.get("version")


def install(prefix: pathlib.Path, spec: str, probe: pathlib.Path) -> bool:
    if probe.is_file():
        return True
    prefix.mkdir(parents=True, exist_ok=True)
    r = subprocess.run(
        ["npm", "install", "--no-audit", "--no-fund", "--no-save", "--prefix", str(prefix), spec],
        capture_output=True, text=True, timeout=600,
    )
    if r.returncode != 0 or not probe.is_file():
        print(f"could not install {spec}; this check needs the network.")
        print(r.stderr.strip() or r.stdout.strip())
        return False
    return True


def runtime_sources() -> list[pathlib.Path]:
    files = [RUNTIME / "glyph-prelude.d.ts", RUNTIME / "glyph-bootstrap.ts"]
    files += sorted(f for f in (RUNTIME / "std").glob("*.ts") if not f.name.endswith(".d.ts"))
    files += sorted(
        f for f in (RUNTIME / "internal").glob("*.ts") if not f.name.endswith(".d.ts") and f != JSX_HELPERS
    )
    return files


def locked(lockfile: pathlib.Path, package: str) -> str | None:
    lock = json.loads(lockfile.read_text())
    entry = lock.get("packages", {}).get(f"node_modules/{package}")
    return entry.get("version") if entry else None


def run_pass(tsc: pathlib.Path, where: pathlib.Path, files: list[pathlib.Path],
             types: list[str], type_roots: pathlib.Path,
             paths: dict[str, list[str]] | None = None) -> tuple[bool, str]:
    where.mkdir(parents=True, exist_ok=True)
    extra = {"paths": paths} if paths else {}
    config = {
        "compilerOptions": {**OPTIONS, "types": types, "typeRoots": [str(type_roots)], **extra},
        "files": [str(f) for f in files],
    }
    (where / "tsconfig.json").write_text(json.dumps(config, indent=2) + "\n")
    r = subprocess.run(
        ["node", str(tsc), "-p", str(where / "tsconfig.json"), "--pretty", "false"],
        cwd=RUNTIME, capture_output=True, text=True, timeout=600,
    )
    out = (r.stdout + r.stderr).strip()
    return r.returncode == 0 and not out, out


# The last release whose emission is `React.createElement` (before D86). The
# matrix holds every later emission to what this one compiled against.
BASELINE = "0.1.206"

# `@types/react` versions the matrix runs, with the React and `@types/react-dom`
# each is installed beside. The "react18" row is installed from the React 18
# fixture's own lockfile with `npm ci`; the "todo" row takes all four versions
# from the todo app's lockfile.
REACT_TYPES = [
    ("16", "16.14.0", "16"),
    ("17", "17", "17"),
    ("18.2.8", "18.3.1", "18"),
    ("18.2.40", "18.3.1", "18"),
    ("18.2.58", "18.3.1", "18"),
    ("react18", None, None),
    ("19", "19", "19"),
    ("todo", None, None),
]
TODO = ROOT / "examples" / "apps" / "todo"


def react_matrix(cache: pathlib.Path) -> bool:
    """Pass 4: the todo app's full `check` per `@types/react`, under the
    compiler being tested and under `BASELINE`. True when no version that
    passes under the baseline fails under the build."""
    sys.path.insert(0, str(ROOT / "scripts"))
    import glyph_bin

    new = glyph_bin.resolve()
    base_prefix = cache / f"glyph-{BASELINE}"
    old = base_prefix / "node_modules" / ".bin" / "glyph"
    if not install(base_prefix, f"@glyphlang/glyph@{BASELINE}", old):
        return False
    ok = True
    rows = []
    for types, react, dom in REACT_TYPES:
        version = types
        if types == "react18":
            version = f"react18-{locked(REACT18 / 'package-lock.json', '@types/react')}"
        elif types == "todo":
            version = f"todo-{locked(TODO_LOCK, '@types/react')}"
            react, dom = locked(TODO_LOCK, "react"), locked(TODO_LOCK, "@types/react-dom")
        where = cache / "react-matrix" / f"types-react-{version}"
        probe = where / "node_modules" / "@types" / "react" / "package.json"
        if not probe.is_file():
            if where.exists():
                shutil.rmtree(where)
            (where / "src").mkdir(parents=True)
            if types == "react18":
                # The fixture's own manifest and lockfile, so the pair is the
                # pinned one; `glyph` marks the copy as a resolution root.
                manifest = json.loads((REACT18 / "package.json").read_text())
                manifest["glyph"] = {}
                manifest["type"] = "module"
                shutil.copy(REACT18 / "package-lock.json", where / "package-lock.json")
                command = ["npm", "ci", "--no-audit", "--no-fund"]
            else:
                manifest = {
                    "name": "matrix", "private": True, "type": "module", "glyph": {},
                    "dependencies": {
                        "react": react, "react-dom": react,
                        "@types/react": types if types != "todo" else version[len("todo-"):],
                        "@types/react-dom": dom,
                    },
                }
                command = ["npm", "install", "--no-audit", "--no-fund"]
            (where / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
            r = subprocess.run(command, cwd=where, capture_output=True, text=True, timeout=600)
            if r.returncode != 0 or not probe.is_file():
                print(f"could not install @types/react@{version}; this check needs the network.")
                print(r.stderr.strip() or r.stdout.strip())
                return False
        installed = json.loads(probe.read_text())["version"]
        if types in ("react18", "todo"):
            installed += " (fixture)" if types == "react18" else " (todo)"
        for f in ("app.glyph", "main.glyph"):
            shutil.copy(TODO / f, where / "src" / f)
        verdicts = []
        for binary in (old, new):
            r = subprocess.run([str(binary), "check", "--no-test", "src"], cwd=where,
                               capture_output=True, text=True, timeout=600)
            verdicts.append((r.returncode == 0, (r.stdout + r.stderr).strip()))
        (old_ok, _), (new_ok, new_out) = verdicts
        if old_ok and not new_ok:
            ok = False
            label = "REGRESSION"
        elif not old_ok and not new_ok:
            label = "pre-existing (fails under both)"
        else:
            label = "ok"
        rows.append((installed, old_ok, new_ok, label, new_out))
    print(f"pass @types/react matrix (todo app, full check, {BASELINE} against this build):")
    for installed, old_ok, new_ok, label, out in rows:
        print(f"  @types/react {installed:19} {BASELINE}: {'pass' if old_ok else 'fail'}  "
              f"this build: {'pass' if new_ok else 'fail'}  {label}")
        if label == "REGRESSION":
            print("\n".join("    " + line for line in out.splitlines()[-20:]))
    return ok


def main() -> int:
    if shutil.which("npm") is None or shutil.which("node") is None:
        print("npm and node are needed; this check installs and runs TypeScript.")
        return 1
    types_node = pinned_types_node()
    if types_node is None:
        print(f"no `{TYPES_NODE_ALIAS}` (@types/node) pinned in {CI_LOCK.relative_to(ROOT)}; pass 2 needs one.")
        return 1

    cache = cache_root()
    ts_prefix = cache / f"typescript-{FLOOR}"
    tsc = ts_prefix / "node_modules" / "typescript" / "bin" / "tsc"
    node_prefix = cache / f"types-node-{types_node}"
    node_roots = node_prefix / "node_modules" / "@types"
    if not install(ts_prefix, f"typescript@{FLOOR}", tsc):
        return 1
    if not install(node_prefix, f"@types/node@{types_node}", node_roots / "node" / "package.json"):
        return 1
    react_dirs = []
    for lockfile, major in ((TODO_LOCK, "the todo app, React 19"), (REACT18 / "package-lock.json", "React 18")):
        types_react = locked(lockfile, "@types/react")
        if types_react is None:
            print(f"no @types/react pinned in {lockfile.relative_to(ROOT)}; pass 3 needs one.")
            return 1
        react_prefix = cache / f"types-react-{types_react}"
        react_dir = react_prefix / "node_modules" / "@types" / "react"
        if not install(react_prefix, f"@types/react@{types_react}", react_dir / "package.json"):
            return 1
        react_dirs.append((types_react, major, react_dir))
    empty = cache / "no-types"
    if empty.exists():
        shutil.rmtree(empty)
    empty.mkdir(parents=True)

    sources = runtime_sources()
    shims = RUNTIME / "glyph-node-shims.d.ts"
    passes = [
        ("without @types/node", cache / "pass-shims", [shims, *sources], [], empty),
        (f"with @types/node {types_node}", cache / "pass-types-node", sources, ["node"], node_roots),
    ]
    for types_react, major, react_dir in react_dirs:
        react_paths = {
            "react": [str(react_dir / "index.d.ts")],
            "react/jsx-runtime": [str(react_dir / "jsx-runtime.d.ts")],
        }
        passes.append(
            (f"rendering JSX, with @types/react {types_react} ({major})",
             cache / f"pass-jsx-{types_react}", [JSX_HELPERS], [], empty, react_paths),
        )
    failed = False
    for label, where, files, types, roots, *rest in passes:
        ok, out = run_pass(tsc, where, files, types, roots, *rest)
        if ok:
            print(f"pass {label}: OK")
        else:
            failed = True
            print(f"pass {label}: the runtime does not compile on TypeScript {FLOOR}, the documented floor:\n")
            print(out)
            print()
    if not react_matrix(cache):
        failed = True
        print("pass @types/react matrix: the build fails a version the baseline passes.\n")
    if failed:
        return 1
    print(f"runtime floor OK: {len(sources) + 1} runtime files compile under TypeScript {FLOOR} "
          f"(--strict), with and without @types/node, the JSX helpers against @types/react 18 and 19, and "
          f"the todo app passes full check on every @types/react in the matrix that {BASELINE} passes.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
