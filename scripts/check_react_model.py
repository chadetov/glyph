#!/usr/bin/env python3
"""The checker's React hook table must be React's own declarations.

`glyph-typechecker/src/react_model.rs` types React's hooks for a project whose
installed `@types/react` has major version 18 or 19 (G257, G637, D82). The
table was read off `@types/react` once, and a table read once is a snapshot: a
`@types/react` release that changes `useMemo`'s parameters would leave Glyph
checking a call against a signature React no longer declares, and the Rust
suite cannot notice, because it has no TypeScript to ask.

So this asks it. It loads the TypeScript and each `@types/react` pinned in
`.github/ci-tools` (`types-react18`, `types-react19`), reads every export of
`react` through the TypeScript API, and holds to each the rows the table lists
for that major:

- each modeled hook (`HOOK_ROWS`), and each modeled function that is not a
  hook (`FN_ROWS`, `createContext`), is declared, and exactly one of its overloads
  prints, under `checker.signatureToString`, as the row's `ts` text: the same
  parameters, the same type parameters and the same return;
- that overload's parameter count is the row's `arity`, a trailing parameter
  whose type is `undefined` not counted (Glyph cannot pass one), and its
  generic parameter count is the row's when the row binds written type
  arguments;
- the overload returns a tuple exactly when the row's Glyph signature returns a
  hook result pair, of the same length;
- each modeled type (`TYPE_ROWS`) is declared with the row's text, comments
  dropped;
- each hook hover names as unmodeled (`UNMODELED_HOOKS`) is exported by each
  major it lists, so the note never names a hook React does not have, and is
  not also a row for that major;
- the pinned majors are `MODELED_MAJORS`, one copy each.

The Rust side of each row (that its `glyph` text is the signature the checker
builds, and its `arity` that signature's) is asserted by the tests in
`react_model.rs`. Together they tie the declaration to the checker through the
row.

`GLYPH_REACT_TYPES_DIR` points the check at one other copy of `@types/react`
instead, held to the rows of its own major, which is how it is broken by hand
to show it fails.

Hard-fails (exit 1) on any difference, printing each one.
"""

from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TABLE = ROOT / "glyph-compiler/crates/glyph-typechecker/src/react_model.rs"
CI_TOOLS = ROOT / ".github/ci-tools/node_modules"

PROBE = r"""
const ts = require(process.argv[1]);
const typesDir = process.argv[2];
const FUNCTIONS = JSON.parse(process.argv[3]);
const file = "/__glyph_probe__/probe.ts";
const text = 'import * as R from "react";\nexport {};\n';
const options = {
  lib: ["lib.esnext.d.ts", "lib.dom.d.ts"], strict: true, noEmit: true, types: [],
  baseUrl: "/", paths: { react: [typesDir + "/index.d.ts"] },
  moduleResolution: ts.ModuleResolutionKind.Node10,
};
const host = ts.createCompilerHost(options);
const read = host.getSourceFile.bind(host);
host.getSourceFile = (name, lang) =>
  name === file ? ts.createSourceFile(file, text, ts.ScriptTarget.ESNext) : read(name, lang);
const program = ts.createProgram([file], options, host);
const checker = program.getTypeChecker();
const binding = program.getSourceFile(file).statements[0].importClause.namedBindings.name;
const mod = checker.getAliasedSymbol(checker.getSymbolAtLocation(binding));
const out = { version: require(typesDir + "/package.json").version, hooks: {}, types: {}, exports: [] };
const flags = ts.TypeFormatFlags.NoTruncation | ts.TypeFormatFlags.WriteArrowStyleSignature;
for (const s of checker.getExportsOfModule(mod)) {
  out.exports.push(s.name);
  const decl = (s.declarations || [])[0];
  if (decl && (ts.isTypeAliasDeclaration(decl) || ts.isInterfaceDeclaration(decl))) {
    out.types[s.name] = decl.getText().replace(/\/\*[\s\S]*?\*\//g, "").replace(/\s+/g, " ").trim();
    continue;
  }
  if (!/^use[A-Z]/.test(s.name) && !FUNCTIONS.includes(s.name)) continue;
  out.hooks[s.name] = checker.getTypeOfSymbol(s).getCallSignatures().map((sig) => {
    const params = sig.getParameters().map((p) => {
      const d = p.valueDeclaration;
      const t = checker.getTypeOfSymbolAtLocation(p, d);
      return {
        optional: !!(d.questionToken || d.initializer),
        undefinedOnly: !!(t.flags & ts.TypeFlags.Undefined),
      };
    });
    const ret = checker.getReturnTypeOfSignature(sig);
    return {
      text: checker.signatureToString(sig, undefined, flags),
      params,
      generics: (sig.typeParameters || []).length,
      tuple: checker.isTupleType(ret) ? checker.getTypeArguments(ret).length : null,
    };
  });
}
console.log(JSON.stringify(out));
"""


def majors_of(body: str) -> list[int]:
    return [int(m) for m in re.findall(r"\d+", re.search(r"majors: &\[(.*?)\]", body).group(1))]


def rust_rows(src: str) -> tuple[list[dict], list[dict], list[dict], list[int]]:
    """The rows `react_model.rs` holds, read off its source. A function row
    (`FN_ROWS`) is held to its declaration exactly as a hook row is."""
    hooks = []
    bodies = []
    block = re.search(r"pub const HOOK_ROWS: &\[HookRow\] = &\[(.*?)\n\];", src, re.S)
    bodies += re.findall(r"HookRow \{(.*?)\n    \}", block.group(1), re.S)
    block = re.search(r"pub const FN_ROWS: &\[HookRow\] = &\[(.*?)\];\n", src, re.S)
    bodies += re.findall(r"HookRow \{(.*?)\n\s*\}", block.group(1), re.S)
    for body in bodies:
        row = {
            "name": re.search(r'name: "([^"]+)"', body).group(1),
            "majors": majors_of(body),
            "generics": re.findall(r'"([^"]+)"', re.search(r"generics: &\[(.*?)\]", body).group(1)),
            "arity": tuple(int(x) for x in re.search(r"arity: \((\d+), (\d+)\)", body).groups()),
            "glyph": re.search(r'glyph: "([^"]+)"', body).group(1),
            "ts": re.search(r'ts: "([^"]+)"', body).group(1),
        }
        hooks.append(row)
    types = []
    block = re.search(r"pub const TYPE_ROWS: &\[TypeRow\] = &\[(.*?)\n\];", src, re.S)
    for body in re.findall(r"TypeRow \{(.*?)\n    \}", block.group(1), re.S):
        types.append({
            "name": re.search(r'name: "([^"]+)"', body).group(1),
            "majors": majors_of(body),
            "ts": re.search(r'ts: "([^"]+)"', body).group(1),
        })
    block = re.search(r"pub const UNMODELED_HOOKS: &\[\(&str, &\[u32\]\)\] = &\[(.*?)\n\];", src, re.S)
    unmodeled = [
        {"name": name, "majors": [int(m) for m in re.findall(r"\d+", majors)]}
        for name, majors in re.findall(r'\("([^"]+)", &\[([^\]]*)\]\)', block.group(1))
    ]
    block = re.search(r"pub const MODELED_MAJORS: &\[u32\] = &\[(.*?)\];", src, re.S)
    majors = [int(m) for m in re.findall(r"\d+", block.group(1))]
    return hooks, types, unmodeled, majors


def glyph_tuple_len(glyph: str) -> int | None:
    """How many elements the row's Glyph signature returns as a hook result
    pair, or None when it returns something else."""
    ret = glyph.rsplit(") -> ", 1)[1]
    if not ret.startswith("["):
        return None
    depth, count = 0, 1
    for ch in ret[1:-1]:
        if ch in "<([":
            depth += 1
        elif ch in ">)]":
            depth -= 1
        elif ch == "," and depth == 0:
            count += 1
    return count


def counted_params(params: list[dict]) -> tuple[int, int]:
    """(required, total) for an overload, a trailing `undefined`-only
    parameter not counted: no Glyph value is one."""
    kept = list(params)
    while kept and kept[-1]["undefinedOnly"] and kept[-1]["optional"]:
        kept.pop()
    return sum(1 for p in kept if not p["optional"]), len(kept)


def declared_in(node: str, tsc: pathlib.Path, types_dir: pathlib.Path, functions: list[str]) -> dict | None:
    """Every export of `react` in the `@types/react` at `types_dir`, with the
    overloads of each hook and of each function in `functions`."""
    res = subprocess.run(
        [node, "-e", PROBE, str(tsc), str(types_dir), json.dumps(functions)],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        print(res.stderr, file=sys.stderr)
        return None
    return json.loads(res.stdout)


def check_major(declared: dict, hooks: list[dict], types: list[dict], unmodeled: list[dict]) -> list[str]:
    """What differs between one `@types/react` and the rows for its major."""
    problems: list[str] = []
    version = declared["version"]
    major = int(version.split(".")[0])
    for row in (r for r in hooks if major in r["majors"]):
        sigs = declared["hooks"].get(row["name"])
        if sigs is None:
            problems.append(f"`{row['name']}` is modeled and @types/react {version} does not declare it")
            continue
        matching = [s for s in sigs if s["text"] == row["ts"]]
        if len(matching) != 1:
            listed = "\n      ".join(s["text"] for s in sigs)
            problems.append(
                f"`{row['name']}`: {len(matching)} overloads print as the row's\n"
                f"      {row['ts']}\n    and the declared overloads are\n      {listed}"
            )
            continue
        sig = matching[0]
        if counted_params(sig["params"]) != row["arity"]:
            problems.append(
                f"`{row['name']}` takes {counted_params(sig['params'])} (required, total) parameters, "
                f"and the row says {row['arity']}"
            )
        if row["generics"] and sig["generics"] != len(row["generics"]):
            problems.append(
                f"`{row['name']}` has {sig['generics']} type parameters, and the row binds {len(row['generics'])}"
            )
        if sig["tuple"] != glyph_tuple_len(row["glyph"]):
            problems.append(
                f"`{row['name']}` returns a tuple of {sig['tuple']}, and the row's Glyph signature "
                f"returns {glyph_tuple_len(row['glyph'])}"
            )

    for row in (r for r in types if major in r["majors"]):
        text = declared["types"].get(row["name"])
        if text is None:
            problems.append(f"`{row['name']}` is modeled and @types/react {version} does not declare it")
        elif text.replace("export ", "", 1) != row["ts"]:
            problems.append(f"`{row['name']}` is declared as\n      {text}\n    and the row holds\n      {row['ts']}")

    for row in (r for r in unmodeled if major in r["majors"]):
        name = row["name"]
        if name not in declared["exports"]:
            problems.append(f"hover names `{name}` as an unmodeled hook and @types/react {version} does not export it")
        elif any(r["name"] == name and major in r["majors"] for r in hooks):
            problems.append(f"`{name}` is both a modeled row and an unmodeled hook under {major}")
    return problems


def main() -> int:
    node = shutil.which("node")
    if node is None:
        print("check_react_model: node is required", file=sys.stderr)
        return 1
    hooks, types, unmodeled, majors = rust_rows(TABLE.read_text())
    tsc = CI_TOOLS / "typescript"
    override = os.environ.get("GLYPH_REACT_TYPES_DIR")
    dirs = [pathlib.Path(override)] if override else [CI_TOOLS / f"types-react{m}" for m in majors]
    missing = [d for d in dirs if not (d / "index.d.ts").exists()]
    if not tsc.exists() or missing:
        need = ", ".join(f"{d}/index.d.ts" for d in missing) or str(tsc)
        print(f"check_react_model: run `npm ci` in .github/ci-tools first (need {need})", file=sys.stderr)
        return 1

    problems: list[str] = []
    seen: list[int] = []
    matched: list[str] = []
    for d in dirs:
        functions = sorted({r["name"] for r in hooks if not r["name"].startswith("use")})
        declared = declared_in(node, tsc, d, functions)
        if declared is None:
            return 1
        version = declared["version"]
        major = int(version.split(".")[0])
        if major not in majors:
            problems.append(f"@types/react {version} at {d} is not a major the table models ({majors})")
            continue
        if not override and d.name != f"types-react{major}":
            problems.append(f"{d.name} holds @types/react {version}")
        seen.append(major)
        matched.append(
            f"{sum(1 for r in hooks if major in r['majors'])} hook and function rows and "
            f"{sum(1 for r in types if major in r['majors'])} types match @types/react {version}"
        )
        found = check_major(declared, hooks, types, unmodeled)
        problems += [f"@types/react {version}: {p}" for p in found]
    if not override and sorted(seen) != sorted(majors):
        problems.append(f"the pinned majors are {sorted(seen)}, and the table models {majors}")

    if problems:
        print("check_react_model: the React table disagrees with the pinned @types/react:")
        for p in problems:
            print(f"  - {p}")
        return 1
    print(f"check_react_model: {'; '.join(matched)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
