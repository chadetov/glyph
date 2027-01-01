#!/usr/bin/env python3
"""Every complete stdlib signature must agree with the runtime, both ways.

The checker types a call to `fs.read_text` or `array.map` from a row in
`glyph-typechecker/src/stdlib.rs`. The function that actually runs is the
TypeScript under `glyph-compiler/runtime/std/`. Nothing compared the two: a row
could declare a parameter the runtime does not take, or a return the runtime
does not produce, and every check the checker makes with it would be a check
against the wrong function. `tsc` on a full build sees the runtime and not the
row, so it cannot notice either.

This asks `tsc` directly. For every export whose signature in `glyph llms
--json` is complete (no `?`, so the row claims a type at every position), it

  1. writes the signature as a Glyph type alias, `pub type S3 = fn(string) ->
     Result<string, fs.FsError>`, and builds the module with the compiler under
     test, so the lowering to TypeScript is the emitter's own (`int`,
     `Nullable<T>`, `async fn` and the rest map exactly the way a program's do);
  2. quantifies the alias's type parameters onto the function, because a Glyph
     function type cannot yet be generic (generic `Ty::Fn` is a later release)
     and `tsc` compares two generic signatures by unifying them, which a generic
     alias of a plain function would not let it do;
  3. reads every top-level parameter the alias declares as `Array<X>` as
     `ReadonlyArray<X>`, and leaves the return type `Array<X>`;
  4. binds the runtime export to the declared type and a value of the declared
     type to the runtime export's type, one line each, and runs the pinned
     TypeScript over the result.

A stdlib function never mutates an array it is passed; the runtime declares
every array parameter `ReadonlyArray<T>`, and the signature gate holds every
row to it. Step 3 is how. Glyph has no readonly array, so a row cannot spell
the distinction, and every array a program holds is assignable to both. Read
as readonly, a declared array parameter does not fit a runtime parameter that
takes a mutable `Array<X>`, so a runtime function that could mutate its input
fails runtime to declared. Returns stay mutable because a program may `mut`
the array it gets back.

Runtime to declared fails when the runtime cannot be called the way the row
says it can. Declared to runtime fails when the row describes a function the
runtime is not, for example one with fewer parameters or a wider return.

A mismatch the ledger already records is listed in KNOWN with its gap number,
per row and direction. The check fails on a mismatch not in KNOWN, and on a
KNOWN entry that now passes, so a fix has to take its entry out with it.

A stdlib type whose members the checker models (`set.Set<T>`, `sqlite.Db`,
`fs.FsError`) is held to its runtime type the same way. `glyph llms --json`
publishes each such type's member table; this writes the table as a Glyph
record alias, quantifies it over the type's own parameters inside a generic
function, and assigns it to the runtime's `export type` and back. Assignment
between two object types fails on a member either side lacks, so a member added
to the runtime `Set` and not to the table fails here, and so does one the table
claims the runtime does not have. A table that leaves a position `?` cannot be
compared member by member; for it the two member-name sets are compared
instead, so the names are held to the runtime even where the types are not.
A member generic in a parameter of its own (`random.Rng`'s `pick`), or with a
parameter a call may leave out (`bool`), is compared alone, the way a row is,
and the record is compared with the runtime type less that member.

The stdlib types the checker names without modeling them
(`OPAQUE_STDLIB_TYPES` in `assign.rs`: `timers.Timer`, `bytes.Bytes`, ...)
are refused against a `string`, `number`, `bigint` or `bool`, both ways
(G563, D49). That rule is only sound while each is an object type in its
runtime file, so each is held to it here, in the same `tsc` run: a value of
it is assigned to `object`, and each of the eight pairings with a primitive
carries `@ts-expect-error`, which `tsc` reports as unused the moment one of
them is accepted.

A row whose type parameter carries a bound (`type_param_bounds` in the llms
document: `math.max` is `fn(N, N) -> N` with `N: number`) is compared with each
such parameter replaced by its bound, where the runtime's plain function sits.

Every other `std` function is held to the runtime too, by position (G895).
The pinned TypeScript reads each runtime export's parameters, and a function
fails when the checker holds an argument to less than the runtime declares: a
row with a `?` at a parameter the runtime types (anything but `any` or
`unknown`), or no row at all while the runtime types a parameter. `check
--no-tsc` passes such a call and full `check` refuses it. A function whose row
the checker withholds, because it types the call by a rule of its own, is
listed in `stdlib_loose.WITHHELD` with the code that refuses any other
argument. The ones that were loose when this landed are listed in
`stdlib_loose.LOOSE`, each with its positions and the batch its fix is in; the
list only shrinks (`test_stdlib_loose.py`), and an entry whose function now
matches, or whose positions changed, fails here until the entry follows it.

A parameter that takes "a function of either kind" (`EITHER_KIND_PARAMS` in
`stdlib.rs`, `stdlib_loose.EITHER_KIND` here: `http.listen`'s handler and the
thunks of the five `std/task` joins) is written in the row as the sync form,
`fn(A) -> R`, and accepted at a call as that or as `async fn(A) -> R`. The
runtime declares it as `(a: A) => R | Promise<R>`, so the emitted alias's
parameter there is compared as returning `R | Promise<R>`. An `Array` of the
function type is compared the same way on its element (`ReadonlyArray<() => T
| Promise<T>>`). The two lists must agree.

A parameter whose type parameter takes only a function (`FUNCTION_VALUE_PARAMS`
in `stdlib.rs`, `stdlib_loose.FUNCTION_VALUE` here: `time.debounce`'s
function) is written in the row as a bare type parameter, `fn(Duration, F) ->
F`, and the checker refuses any argument that is not a function. The result
has the argument's parameters with its return replaced by `void`, which no
Glyph type spells, so `glyph llms` publishes the row as `fn(Duration, F) -> F
with return void`. It stands for the runtime's variadic generic, `f: (...args:
A) => void` answering `(...args: A) => void` with `A extends
ReadonlyArray<unknown>`, which Glyph cannot write, so the emitted alias is read
as that generic: the parameter becomes `(...args: A) => R` for a fresh `R`,
and the return `(...args: A) => void` when the row says `with return void`,
`(...args: A) => R` when it does not. Runtime to declared then fails on a row
that claims the result returns what `f` returns. The two lists must agree.

`--llms-json FILE` reads the signatures from a saved `glyph llms --json`
instead of asking the binary. It exists to break the gate on purpose: edit one
signature in a copy and the check has to fail.

Exits 1 on any unexpected result, printing the row, the direction and `tsc`'s
own message.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

import glyph_bin
import stdlib_loose

ROOT = pathlib.Path(__file__).resolve().parent.parent
CI_TOOLS = ROOT / ".github/ci-tools"

RUNTIME_TO_DECLARED = "runtime -> declared"
DECLARED_TO_RUNTIME = "declared -> runtime"

# Mismatches the ledger records, as (module, export, direction) -> gap. Each one
# is a row in docs/dogfooding-gaps.md. Fixing the row or the runtime makes the
# entry pass, and the check then fails until the entry is removed here.
KNOWN: dict[tuple[str, str, str], str] = {
    # The row says `Array<K>`; the checker answers `Array<string>` for a
    # numeric key at the call site, and the runtime spells that case as
    # `Array<K extends string ? K : string>`, which the row cannot.
    ("std/record", "keys", RUNTIME_TO_DECLARED): "G401",
    ("std/record", "keys", DECLARED_TO_RUNTIME): "G401",
}

# Names a rendered signature may carry unqualified that are types, not type
# parameters: the prelude's own, and the two the prelude declares ambiently for
# `std/json`. Anything else bare must be a single capital letter (a type
# parameter, as `display_ty` renders `Ty::Param`); a new bare name stops the
# check rather than being guessed at.
BARE_TYPES = {
    "Array", "Option", "Result", "Record", "Nullable", "Issue", "Schema",
    "string", "number", "int", "bigint", "bool", "void", "unknown", "never", "fn", "async",
}

IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*")
FIELD_NAME = re.compile(r"\b[A-Za-z_][A-Za-z0-9_]*\??:")
STRING_LIT = re.compile(r'"(?:[^"\\]|\\.)*"')
FN_SIG = re.compile(r"(?:async )?fn\(")
# `indent?:` marks an optional record field; only a `?` standing for a type
# is a hole.
OPTIONAL_FIELD = re.compile(r"\?:")


def has_hole(text: str) -> bool:
    """Whether a rendered type has a `?` the checker reads as `unknown`."""
    return "?" in OPTIONAL_FIELD.sub(":", STRING_LIT.sub("", text))


def typescript_dir() -> pathlib.Path | None:
    """The pinned TypeScript: CI's locked tree, else NODE_PATH or the global prefix."""
    candidates = [CI_TOOLS / "node_modules/typescript"]
    for p in os.environ.get("NODE_PATH", "").split(os.pathsep):
        if p:
            candidates.append(pathlib.Path(p) / "typescript")
    if shutil.which("npm"):
        r = subprocess.run(["npm", "root", "-g"], capture_output=True, text=True)
        if r.returncode == 0:
            candidates.append(pathlib.Path(r.stdout.strip()) / "typescript")
    for c in candidates:
        if (c / "package.json").is_file():
            return c
    return None


def pinned_version() -> str:
    return json.loads((CI_TOOLS / "package.json").read_text())["dependencies"]["typescript"]


# The suffix `glyph llms` writes after a row whose result is the function
# argument with its return replaced by `void` (`FUNCTION_VALUE_PARAMS`).
VOID_RETURN = " with return void"
void_return_rows: set[tuple[str, str]] = set()


def complete_rows(doc: dict) -> list[tuple[str, str, str, int | None]]:
    """(module, export, signature, omittable) for every value export with a complete signature.

    A function whose trailing parameters may be left out publishes `call_forms`
    instead of a signature (G308). It is checked as its longest form with the
    parameters past the shortest form's arity optional, which is the row the
    checker enforces, so `omittable` is the shortest form's arity; it is
    `None` for every other row.
    """
    rows = []
    for module in doc["stdlib"]["modules"]:
        for e in module["exports"]:
            sig = e.get("signature")
            omittable = None
            forms = e.get("call_forms")
            if forms:
                sig = forms[-1]
                # Split by `top_params`, which reads a parameter that is
                # itself a function type (`fn(T) -> bool`) as one.
                omittable = len(top_params(forms[0]))
            if e["kind"] != "value" or sig is None or e.get("signature_partial"):
                continue
            if sig.endswith(VOID_RETURN):
                sig = sig[: -len(VOID_RETURN)]
                void_return_rows.add((module["path"], e["name"]))
            # A bounded stdlib parameter (`math.max`'s `N: number`, record 434)
            # is compared at its bound: the runtime is the plain function
            # there, and `int` lowers to `number`, so the emitted code is the
            # same however a call binds it.
            for param, bound in (e.get("type_param_bounds") or {}).items():
                sig = re.sub(rf"\b{re.escape(param)}\b", bound, sig)
            if has_hole(sig):
                # `signature_partial` is what says a row has holes; a `?` it
                # did not mention means the two disagree, and a row with a hole
                # has no declared type to compare at that position.
                raise SystemExit(f"{module['path']}::{e['name']}: `?` in a row llms calls complete: {sig}")
            rows.append((module["path"], e["name"], sig, omittable))
    return rows


# (module, type, member) -> the shortest call form's arity, for a method whose
# trailing parameters may be left out (`random.Rng`'s `bool`). Filled by
# `member_tables`.
member_omittable: dict[tuple[str, str, str], int] = {}


def member_tables(doc: dict) -> list[tuple[str, str, list[str], list[tuple[str, str]]]]:
    """(module, type, type parameters, [(member, signature)]) for every modeled type."""
    tables = []
    for module in doc["stdlib"]["modules"]:
        for e in module["exports"]:
            m = e.get("members")
            # An empty table is an opaque host handle (`dom.Element`, G254):
            # the checker models no member on purpose, so every member read is
            # E0210, and there is no table to hold against the host's type.
            if e["kind"] != "type" or m is None or not m["members"]:
                continue
            # A member typed by another type of the same module renders bare
            # (`kind: HttpErrorKind`); qualify it the way a program would.
            own = {x["name"] for x in module["exports"] if x["kind"] == "type"}
            short = module["path"].removeprefix("std/")

            def qualify(sig: str) -> str:
                return re.sub(
                    r"(?<![.\w])([A-Z][A-Za-z0-9_]+)\b",
                    lambda mm: f"{short}.{mm.group(1)}" if mm.group(1) in own else mm.group(1),
                    sig,
                )

            members = [(x["name"], qualify(x["signature"])) for x in m["members"]]
            for x in m["members"]:
                if x.get("call_forms"):
                    member_omittable[(module["path"], e["name"], x["name"])] = len(top_params(x["call_forms"][0]))
            tables.append((module["path"], e["name"], m["type_params"], members))
    return tables


def table_complete(members: list[tuple[str, str]]) -> bool:
    return all(not has_hole(sig) for _, sig in members)


def names_in(sig: str) -> tuple[list[str], set[str]]:
    """Type parameters in first-appearance order, and the modules qualified names use."""
    params: list[str] = []
    modules: set[str] = set()
    # Record field names (`{ ms: ... }`, `{ code?: ... }`) are not types.
    bare = FIELD_NAME.sub("", STRING_LIT.sub('""', sig))
    for tok in IDENT.findall(bare):
        if "." in tok:
            modules.add(tok.split(".", 1)[0])
        elif tok in BARE_TYPES:
            continue
        elif re.fullmatch(r"[A-Z]", tok):
            if tok not in params:
                params.append(tok)
        else:
            raise SystemExit(
                f"unrecognised bare name `{tok}` in `{sig}`: add it to BARE_TYPES if it is a "
                "type the prelude declares, or teach this script where it comes from"
            )
    return params, modules


def ns(module_path: str) -> str:
    return "rt_" + module_path.removeprefix("std/").replace("/", "_")


CLOSE = {"(": ")", "<": ">", "[": "]", "{": "}"}


def closing(text: str, start: int) -> int:
    """Index of the bracket that closes the one at `start`, or -1.

    Counts all four bracket kinds and skips string literals and the `>` of an
    arrow (`=>`), which is not a bracket.
    """
    stack: list[str] = []
    i = start
    while i < len(text):
        c = text[i]
        if c == '"':
            m = STRING_LIT.match(text, i)
            if m is None:
                return -1
            i = m.end()
            continue
        if c in CLOSE:
            stack.append(CLOSE[c])
        elif c == ">" and i > 0 and text[i - 1] == "=":
            pass
        elif c in ")>]}":
            if not stack or stack.pop() != c:
                return -1
            if not stack:
                return i
        i += 1
    return -1


def split_top_level(text: str) -> list[str] | None:
    """`text` split at the commas no bracket encloses, or None if unbalanced."""
    parts: list[str] = []
    i = last = 0
    while i < len(text):
        c = text[i]
        if c in CLOSE:
            end = closing(text, i)
            if end < 0:
                return None
            i = end + 1
            continue
        if c == '"':
            m = STRING_LIT.match(text, i)
            if m is None:
                return None
            i = m.end()
            continue
        if c == ",":
            parts.append(text[last:i])
            last = i + 1
        i += 1
    parts.append(text[last:])
    return parts


def readonly_params(emitted: str, alias: str, omittable: int | None = None) -> tuple[str, int] | None:
    """Read the alias's top-level `Array<X>` parameters as `ReadonlyArray<X>`.

    With `omittable`, the parameters from that index on are written optional,
    the way the runtime declares a parameter a call may leave out.

    Returns the rewritten module and how many parameters changed, or None when
    the alias, or a function type with a parameter list, is not where it should
    be. Only a parameter whose whole type is `Array<...>` changes; an array
    nested in another type, and the return type, are left as they are.
    """
    m = re.search(rf"^export type {alias}(?:<[^=\n]*>)? = (<[^(\n]*>)?\(", emitted, re.M)
    if m is None:
        return None
    open_at = m.end() - 1
    close_at = closing(emitted, open_at)
    if close_at < 0 or not emitted.startswith(" => ", close_at + 1):
        return None
    inner = emitted[open_at + 1:close_at]
    if not inner.strip():
        return emitted, 0
    params = split_top_level(inner)
    if params is None:
        return None
    changed = 0
    out = []
    for i, p in enumerate(params):
        pm = re.fullmatch(r"(\s*[A-Za-z_][A-Za-z0-9_]*)(\??: )(.*?)(\s*)", p, re.S)
        if pm is None:
            return None
        ty = pm.group(3)
        if ty.startswith("Array<") and closing(ty, len("Array")) == len(ty) - 1:
            ty = "Readonly" + ty
            changed += 1
        colon = "?: " if omittable is not None and i >= omittable else pm.group(2)
        out.append(pm.group(1) + colon + ty + pm.group(4))
    return emitted[:open_at + 1] + ",".join(out) + emitted[close_at:], changed


ASSIGN_RS = ROOT / "glyph-compiler/crates/glyph-typechecker/src/assign.rs"
STDLIB_RS = ROOT / "glyph-compiler/crates/glyph-typechecker/src/stdlib.rs"


def either_kind_params() -> dict[tuple[str, str], tuple[int, ...]] | None:
    """`EITHER_KIND_PARAMS` as `stdlib.rs` writes it, 1-based, or None if absent."""
    m = re.search(r"EITHER_KIND_PARAMS: &\[\(&str, &str, usize\)\] = &\[(.*?)\];", STDLIB_RS.read_text(), re.S)
    if m is None:
        return None
    out: dict[tuple[str, str], tuple[int, ...]] = {}
    for mod, name, idx in re.findall(r'\("([\w/]+)", "(\w+)", (\d+)\)', m.group(1)):
        out[(mod, name)] = tuple(sorted(out.get((mod, name), ()) + (int(idx) + 1,)))
    return out


def function_value_params() -> dict[tuple[str, str], tuple[int, ...]] | None:
    """`FUNCTION_VALUE_PARAMS` as `stdlib.rs` writes it, 1-based, or None if absent."""
    m = re.search(r"FUNCTION_VALUE_PARAMS: &\[\(&str, &str, usize\)\] = &\[(.*?)\];", STDLIB_RS.read_text(), re.S)
    if m is None:
        return None
    out: dict[tuple[str, str], tuple[int, ...]] = {}
    for mod, name, idx in re.findall(r'\("([\w/]+)", "(\w+)", (\d+)\)', m.group(1)):
        out[(mod, name)] = tuple(sorted(out.get((mod, name), ()) + (int(idx) + 1,)))
    return out


def function_value_generic(emitted: str, alias: str, positions: tuple[int, ...], void_return: bool) -> str | None:
    """The alias with the type parameter at each of `positions` read as the
    runtime's variadic generic: `<F>(a0: Duration, a1: F) => F` becomes
    `<A0 extends ReadonlyArray<unknown>, R0>(a0: Duration, a1: (...args: A0)
    => R0) => (...args: A0) => void` when `void_return`, and the return
    `(...args: A0) => R0` when not.

    `positions` are 1-based. Returns None when the alias is not one line with
    its own type parameters, or a position does not hold a bare type
    parameter of it.
    """
    m = re.search(rf"^export type {alias} = <([^>\n]*)>(\(.*)$", emitted, re.M)
    if m is None:
        return None
    tparams = [t.strip() for t in m.group(1).split(",")]
    body = m.group(2)
    close_at = closing(body, 0)
    if close_at < 0:
        return None
    params = split_top_level(body[1:close_at])
    if params is None:
        return None
    replaced: list[str] = []
    for pos in positions:
        if pos > len(params):
            return None
        pm = re.fullmatch(r"\s*[A-Za-z_][A-Za-z0-9_]*\??: ([A-Z])\s*", params[pos - 1])
        if pm is None or pm.group(1) not in tparams:
            return None
        replaced.append(pm.group(1))
    out_params = [t for t in tparams if t not in replaced]
    head, tail = body[: close_at + 1], body[close_at + 1:]
    for i, t in enumerate(replaced):
        rest, ret = f"A{i}", f"R{i}"
        out_params += [f"{rest} extends ReadonlyArray<unknown>", ret]
        head = re.sub(rf"\b{t}\b", f"(...args: {rest}) => {ret}", head)
        tail = re.sub(rf"\b{t}\b", f"(...args: {rest}) => {'void' if void_return else ret}", tail)
    line = f"export type {alias} = <{', '.join(out_params)}>{head}{tail}"
    return emitted[:m.start()] + line + emitted[m.end():]


def either_kind_returns(emitted: str, alias: str, positions: tuple[int, ...]) -> str | None:
    """The alias with each function parameter at `positions` returning `R | Promise<R>`.

    `positions` are 1-based. Returns None when the alias, or a function type
    at one of the positions, is not where it should be.
    """
    m = re.search(rf"^export type {alias}(?:<[^=\n]*>)? = (<[^(\n]*>)?\(", emitted, re.M)
    if m is None:
        return None
    open_at = m.end() - 1
    close_at = closing(emitted, open_at)
    if close_at < 0:
        return None
    params = split_top_level(emitted[open_at + 1:close_at])
    if params is None:
        return None
    out = []
    for i, p in enumerate(params):
        if i + 1 in positions:
            # An array of the function type (`ReadonlyArray<() => T>`, as
            # `readonly_params` wrote it) widens its element's return.
            pm = re.fullmatch(r"(\s*[A-Za-z_][A-Za-z0-9_]*\??: )(ReadonlyArray<)(\(.*)>", p.rstrip(), re.S)
            if pm is None:
                pm = re.fullmatch(r"(\s*[A-Za-z_][A-Za-z0-9_]*\??: )()(\(.*)", p.rstrip(), re.S)
            if pm is None:
                return None
            ty = pm.group(3)
            end = closing(ty, 0)
            if end < 0 or not ty.startswith(" => ", end + 1):
                return None
            ret = ty[end + len(" => ") + 1:]
            widened = f"{ty[:end + 1]} => {ret} | Promise<{ret}>"
            p = f"{pm.group(1)}ReadonlyArray<{widened}>" if pm.group(2) else f"{pm.group(1)}{widened}"
        out.append(p)
    return emitted[:open_at + 1] + ",".join(out) + emitted[close_at:]


def opaque_types() -> list[tuple[str, str]]:
    """`OPAQUE_STDLIB_TYPES` as `assign.rs` writes it (G563)."""
    m = re.search(r"OPAQUE_STDLIB_TYPES: &\[\(&str, &str\)\] = &\[(.*?)\];", ASSIGN_RS.read_text(), re.S)
    return re.findall(r'\("(\w+)", "(\w+)"\)', m.group(1)) if m else []


RUNTIME_STD = ROOT / "glyph-compiler/runtime/std"


def opaque_args(module: str, name: str) -> str:
    """`<unknown, ...>` for a generic opaque type (`stream.Stream<T>`), else ``.

    The rule is about the type whatever its arguments, so each is `unknown`.
    """
    src = (RUNTIME_STD / f"{module}.ts").read_text()
    m = re.search(rf"^export type {name}<([^>=]*)>", src, re.M)
    if m is None:
        return ""
    params = split_top_level(m.group(1)) or []
    return "<" + ", ".join("unknown" for _ in params) + ">"

# Each runtime export's call signatures, read by the pinned TypeScript: per
# parameter its type as `tsc` prints it and whether it is `any` or `unknown`.
RUNTIME_DUMP_JS = r"""
const ts = require(process.argv[2]);
const path = require("path"), fs = require("fs");
const dir = process.argv[3];
const files = fs.readdirSync(dir).filter(f => f.endsWith(".ts") && !f.endsWith(".d.ts")).sort().map(f => path.join(dir, f));
const prog = ts.createProgram(files, {
  strict: true, target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler, lib: ["lib.es2022.d.ts", "lib.dom.d.ts"],
  skipLibCheck: true, types: [],
});
const ch = prog.getTypeChecker();
const flags = ts.TypeFormatFlags.NoTruncation;
const out = {};
for (const f of files) {
  const sym = ch.getSymbolAtLocation(prog.getSourceFile(f));
  if (!sym) continue;
  const mod = "std/" + path.basename(f, ".ts");
  out[mod] = {};
  for (const ex of ch.getExportsOfModule(sym)) {
    const s = ex.flags & ts.SymbolFlags.Alias ? ch.getAliasedSymbol(ex) : ex;
    if (!(s.flags & (ts.SymbolFlags.Function | ts.SymbolFlags.Variable))) continue;
    const decl = s.valueDeclaration || (s.declarations || [])[0];
    if (!decl) continue;
    const sigs = ch.getTypeOfSymbolAtLocation(s, decl).getCallSignatures();
    if (!sigs.length) { out[mod][ex.name] = null; continue; }
    out[mod][ex.name] = sigs.map(sg => sg.parameters.map(p => {
      const t = ch.getTypeOfSymbolAtLocation(p, p.valueDeclaration);
      return { name: p.name, type: ch.typeToString(t, undefined, flags), any: !!(t.flags & (ts.TypeFlags.Any | ts.TypeFlags.Unknown)) };
    }));
  }
}
console.log(JSON.stringify(out));
"""

def runtime_exports(ts_dir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory() as tmp:
        script = pathlib.Path(tmp) / "dump.cjs"
        script.write_text(RUNTIME_DUMP_JS)
        r = subprocess.run(["node", str(script), str(ts_dir), str(RUNTIME_STD)],
                           capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        raise SystemExit("reading the runtime's declarations failed:\n" + r.stderr)
    return json.loads(r.stdout)


def top_params(sig: str) -> list[str]:
    """The parameter types of a rendered `fn(...) -> R`.

    Split by hand rather than with `split_top_level`, which reads emitted
    TypeScript: here the `>` of a nested `->` is not a bracket.
    """
    text = STRING_LIT.sub(lambda m: "_" * len(m.group(0)), sig)
    start = text.index("fn(") + 3
    parts: list[str] = []
    depth = 0
    last = start
    for i in range(start, len(text)):
        c = text[i]
        if c in "([{<":
            depth += 1
        elif c == ">" and text[i - 1] == "-":
            continue
        elif c in ")]}>":
            if depth == 0:
                if c != ")":
                    break
                if sig[last:i].strip():
                    parts.append(sig[last:i].strip())
                return parts
            depth -= 1
        elif c == "," and depth == 0:
            parts.append(sig[last:i].strip())
            last = i + 1
    raise SystemExit(f"cannot split the parameters of `{sig}`")


UNMODELED = "the checker models no signature"


def loose_functions(doc: dict, rt: dict) -> tuple[dict, list[str], set]:
    """(module, name) -> (positions or None, words) for every loose function.

    Also the names `glyph llms` publishes that the runtime does not export,
    which no allowlist can excuse, and the functions whose row the checker
    withholds because it types the call by a rule of its own.
    """
    loose: dict[tuple[str, str], tuple[tuple[int, ...] | None, str]] = {}
    missing: list[str] = []
    withheld: set[tuple[str, str]] = set()
    for module in doc["stdlib"]["modules"]:
        mod = module["path"]
        for e in module["exports"]:
            if e["kind"] != "value":
                continue
            name = e["name"]
            if name not in rt.get(mod, {}):
                missing.append(f"{mod}::{name}")
                continue
            sigs = rt[mod][name]
            if sigs is None:
                continue
            sig = e.get("signature")
            forms = e.get("call_forms")
            if forms:
                sig = forms[-1]
            if sig is None:
                absent = e.get("signature_absent") or ""
                if not absent.startswith(UNMODELED):
                    withheld.add((mod, name))
                    continue
                typed = [p for p in sigs[-1] if not p["any"]]
                if typed:
                    words = ", ".join(f"{p['name']}: {p['type']}" for p in typed)
                    loose[(mod, name)] = (None, f"no row; the runtime declares `{words}`")
                continue
            if not has_hole(sig) or not FN_SIG.match(sig):
                continue
            params = sigs[-1]
            positions = []
            words = []
            for i, p in enumerate(top_params(sig)):
                if not has_hole(p):
                    continue
                if i >= len(params):
                    raise SystemExit(f"{mod}::{name}: the row has parameter {i + 1}, the runtime does not")
                q = params[i]
                if q["any"] and p == "?":
                    continue
                positions.append(i + 1)
                words.append(f"parameter {i + 1} is `{p}` where the runtime declares `{q['type']}`")
            if positions:
                loose[(mod, name)] = (tuple(positions), "; ".join(words))
    return loose, missing, withheld


def check_loose(doc: dict, ts_dir: pathlib.Path) -> bool:
    """Every `std` function against the runtime by position, and the allowlist against both."""
    rt = runtime_exports(ts_dir)
    loose, missing, withheld = loose_functions(doc, rt)
    allowed = stdlib_loose.LOOSE
    ok = True
    for key in sorted(withheld - set(stdlib_loose.WITHHELD)):
        print(f"\nWITHHELD WITHOUT A RULE {key[0]}::{key[1]}: the checker withholds its row and "
              "stdlib_loose.WITHHELD names no rule that holds its argument.")
        ok = False
    for key in sorted(set(stdlib_loose.WITHHELD) - withheld):
        print(f"\nNOT WITHHELD {key[0]}::{key[1]}: stdlib_loose.WITHHELD lists it and the checker "
              "does not withhold its row.")
        ok = False
    for name in missing:
        print(f"\nNO RUNTIME EXPORT {name}: `glyph llms` publishes it and runtime/std does not export it.")
        ok = False
    for key, (positions, words) in sorted(loose.items()):
        entry = allowed.get(key)
        if entry is None:
            print(f"\nLOOSER THAN THE RUNTIME {key[0]}::{key[1]}: {words}. "
                  "Write the row the runtime declares; the allowlist takes no new entry.")
            ok = False
        elif entry.positions != positions:
            print(f"\nALLOWLIST OUT OF DATE {key[0]}::{key[1]}: the entry names "
                  f"{entry.positions or 'no row'}, the function now has {positions or 'no row'} ({words}).")
            ok = False
    for key, entry in sorted(allowed.items()):
        if key not in loose:
            print(f"\nNOW MATCHES {key[0]}::{key[1]}: take its entry out of stdlib_loose.LOOSE "
                  f"(batch {entry.batch}: {entry.gap}).")
            ok = False
    if ok:
        print(f"every std function is held to its runtime parameters, apart from "
              f"{len(allowed)} allowlisted (batch a {sum(e.batch == 'a' for e in allowed.values())}, "
              f"b {sum(e.batch == 'b' for e in allowed.values())}, c {sum(e.batch == 'c' for e in allowed.values())}).")
    return ok


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    ap.add_argument("--llms-json", type=pathlib.Path, help="read signatures from this file")
    args = ap.parse_args()

    if shutil.which("node") is None:
        print("node not found; this check runs TypeScript over the runtime.")
        return 1
    ts_dir = typescript_dir()
    if ts_dir is None:
        print("typescript not found (run `npm ci` in .github/ci-tools, or install it globally).")
        return 1
    ts_version = json.loads((ts_dir / "package.json").read_text())["version"]
    if ts_version != pinned_version():
        print(f"TypeScript at {ts_dir} is {ts_version}, but .github/ci-tools pins {pinned_version()}.")
        return 1

    binary = glyph_bin.resolve()
    if args.llms_json:
        doc = json.loads(args.llms_json.read_text())
    else:
        r = subprocess.run([str(binary), "llms", "--json"], capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            print("`glyph llms --json` failed:\n" + r.stderr)
            return 1
        doc = json.loads(r.stdout)

    loose_ok = check_loose(doc, ts_dir)
    either = either_kind_params()
    if either is None:
        print("found no EITHER_KIND_PARAMS list in stdlib.rs, so no position is compared as either kind.")
        return 1
    if either != stdlib_loose.EITHER_KIND:
        print(f"\nEITHER-KIND LISTS DISAGREE: stdlib.rs names {either}, "
              f"stdlib_loose.EITHER_KIND names {stdlib_loose.EITHER_KIND}.")
        loose_ok = False

    function_value = function_value_params()
    if function_value is None:
        print("found no FUNCTION_VALUE_PARAMS list in stdlib.rs, so no position is compared as a function value.")
        return 1
    if function_value != stdlib_loose.FUNCTION_VALUE:
        print(f"\nFUNCTION-VALUE LISTS DISAGREE: stdlib.rs names {function_value}, "
              f"stdlib_loose.FUNCTION_VALUE names {stdlib_loose.FUNCTION_VALUE}.")
        loose_ok = False

    rows = complete_rows(doc)
    if not rows:
        print("no complete stdlib rows found; the llms document changed shape.")
        return 1
    tables = member_tables(doc)
    if not tables:
        print("no stdlib member tables found; the llms document changed shape.")
        return 1

    sig_lines = ["module sigs", ""]
    imports: set[str] = set()
    generics: dict[str, list[str]] = {}
    for i, (_, _, sig, _) in enumerate(rows):
        params, modules = names_in(sig)
        imports |= modules
        alias = f"S{i}"
        if params:
            generics[alias] = params
        # A parameter used as a `Record`'s key needs a key-shaped bound in
        # Glyph (E0251, D30). The alias is written with `string`, and the
        # emitted header is rewritten to `PropertyKey` below, the bound the
        # runtime declares.
        written = [f"{p}: string" if re.search(rf"\bRecord<{p},", sig) else p for p in params]
        head = f"pub type {alias}<{', '.join(written)}>" if params else f"pub type {alias}"
        sig_lines.append(f"{head} = {sig}")
    # A complete member table is a record alias over the type's own
    # parameters: `pub type M0<T> = { add: fn(T) -> void, ... }`. A member
    # generic in a parameter of its own (`random.Rng`'s `pick`, `fn(Array<T>)
    # -> Option<T>`) cannot be a field there, since a Glyph function type
    # cannot be generic, and nor can one whose trailing parameters may be left
    # out (`bool`), since it cannot spell an optional parameter. Each gets an
    # alias of its own, quantified onto the function below and read with its
    # optional parameters as a row's is, and is compared with the runtime
    # member alone; the record is compared with the runtime type without it.
    own_members: list[tuple[int, str, str]] = []
    own_omittable: dict[str, int] = {}
    own_sig: dict[str, str] = {}
    for i, (module, _, params, members) in enumerate(tables):
        imports.add(module.removeprefix("std/"))
        if not table_complete(members):
            continue
        plain = []
        for member, sig in members:
            used, mods = names_in(sig)
            imports |= mods
            stray = [u for u in used if u not in params]
            if stray and params:
                raise SystemExit(
                    f"{module}::{tables[i][1]}: member `{member}` uses {stray} inside a generic type; "
                    "teach this script to quantify both"
                )
            omittable = member_omittable.get((module, tables[i][1], member))
            if stray or omittable is not None:
                alias = f"G{len(own_members)}"
                if stray:
                    generics[alias] = stray
                if omittable is not None:
                    own_omittable[alias] = omittable
                own_sig[alias] = sig
                own_members.append((i, member, alias))
                head = f"pub type {alias}<{', '.join(stray)}>" if stray else f"pub type {alias}"
                sig_lines.append(f"{head} = {sig}")
            else:
                plain.append((member, sig))
        head = f"pub type M{i}<{', '.join(params)}>" if params else f"pub type M{i}"
        fields = " ".join(f"{name}: {sig}," for name, sig in plain)
        sig_lines.append(f"{head} = {{ {fields} }}")
    # The build copies only the runtime modules a program imports, so every
    # module under test is imported, not just the ones a signature names.
    imports |= {p.removeprefix("std/") for p, _, _, _ in rows}
    opaque = opaque_types()
    if not opaque:
        print("found no OPAQUE_STDLIB_TYPES list in assign.rs, so the opaque types are held to nothing.")
        return 1
    imports |= {m for m, _ in opaque}
    for m in sorted(imports, reverse=True):
        sig_lines.insert(2, f"import std/{m}")
    sig_lines.insert(2 + len(imports), "")

    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        (root / "package.json").write_text(json.dumps(
            {"name": "stdlib-signature-check", "private": True, "type": "module", "glyph": {}}
        ) + "\n")
        (root / "src").mkdir()
        (root / "src/sigs.glyph").write_text("\n".join(sig_lines) + "\n")

        build = subprocess.run(
            [str(binary), "build", "src/", "--out", "dist/", "--no-tsc", "--no-test"],
            cwd=root, capture_output=True, text=True, timeout=300,
        )
        if build.returncode != 0:
            print("the declared signatures do not build as Glyph type aliases:\n")
            print((build.stdout + build.stderr).strip())
            return 1

        dist = root / "dist"
        emitted = (dist / "sigs.ts").read_text()
        # Move each alias's type parameters onto the function it names:
        # `type S0<T> = (a0: T) => T` becomes `type S0 = <T>(a0: T) => T`.
        # A parameter a signature uses as a `Record`'s key is constrained to
        # `PropertyKey`, which TypeScript's `Record<K, V>` requires and the
        # runtime declares (`std/record`, generic in its key since G373).
        sig_of_alias = {f"S{i}": sig for i, (_, _, sig, _) in enumerate(rows)}
        sig_of_alias.update(own_sig)
        for alias, params in generics.items():
            emitted_params = [
                f"{p} extends string" if re.search(rf"\bRecord<{p},", sig_of_alias[alias]) else p for p in params
            ]
            pat = re.compile(rf"^export type {alias}<{re.escape(', '.join(emitted_params))}> = ", re.M)
            bound = [
                f"{p} extends PropertyKey" if re.search(rf"\bRecord<{p},", sig_of_alias[alias]) else p
                for p in params
            ]
            emitted, n = pat.subn(f"export type {alias} = <{', '.join(bound)}>", emitted)
            if n != 1:
                print(f"could not find the emitted alias `{alias}<{', '.join(params)}>` in sigs.ts.")
                return 1
        # Read each alias's top-level array parameters as readonly:
        # `type S0 = <T>(a0: Array<T>) => Array<T>` becomes
        # `type S0 = <T>(a0: ReadonlyArray<T>) => Array<T>`.
        # A row that is not a function (`math.PI` is `number`) has no
        # parameters to read; every other row must have a parameter list.
        for i, (_, _, sig, omittable) in enumerate(rows):
            if not FN_SIG.match(sig):
                continue
            rewritten = readonly_params(emitted, f"S{i}", omittable)
            if rewritten is None:
                print(f"could not find the parameter list of the emitted alias `S{i}` "
                      f"({rows[i][0]}::{rows[i][1]}) in sigs.ts.")
                return 1
            emitted = rewritten[0]
            positions = either.get((rows[i][0], rows[i][1]))
            if positions:
                widened = either_kind_returns(emitted, f"S{i}", positions)
                if widened is None:
                    print(f"could not find the function parameter {positions} of the emitted alias `S{i}` "
                          f"({rows[i][0]}::{rows[i][1]}) in sigs.ts.")
                    return 1
                emitted = widened
            positions = function_value.get((rows[i][0], rows[i][1]))
            if positions:
                generic = function_value_generic(
                    emitted, f"S{i}", positions, (rows[i][0], rows[i][1]) in void_return_rows
                )
                if generic is None:
                    print(f"could not find the type parameter {positions} of the emitted alias `S{i}` "
                          f"({rows[i][0]}::{rows[i][1]}) in sigs.ts.")
                    return 1
                emitted = generic
        for _, _, alias in own_members:
            rewritten = readonly_params(emitted, alias, own_omittable.get(alias))
            if rewritten is None:
                print(f"could not find the parameter list of the emitted alias `{alias}` in sigs.ts.")
                return 1
            emitted = rewritten[0]
        missing_function_value = sorted(set(function_value) - {(m, n) for m, n, _, _ in rows})
        if missing_function_value:
            print(f"FUNCTION_VALUE_PARAMS names {missing_function_value}, which have no complete row.")
            return 1
        missing_either = sorted(set(either) - {(m, n) for m, n, _, _ in rows})
        if missing_either:
            print(f"EITHER_KIND_PARAMS names {missing_either}, which have no complete row.")
            return 1
        (dist / "sigs.ts").write_text(emitted)

        check = ['import type * as S from "./sigs";']
        for m in sorted({p for p, _, _, _ in rows} | {p for p, _, _, _ in tables} | {"std/" + m for m, _ in opaque}):
            check.append(f'import * as {ns(m)} from "./.glyph-runtime/{m}";')
        check.append("")
        line_of: dict[int, tuple[int, str]] = {}
        for i, (module, name, _, _) in enumerate(rows):
            value = f"{ns(module)}.{name}"
            check.append(f"// {module}::{name}")
            check.append(f"declare const d{i}: S.S{i};")
            check.append(f"export const f{i}: S.S{i} = {value};")
            line_of[len(check)] = (i, RUNTIME_TO_DECLARED)
            check.append(f"export const r{i}: typeof {value} = d{i};")
            line_of[len(check)] = (i, DECLARED_TO_RUNTIME)
        # A member table against the runtime type, both ways, inside a
        # function generic over the type's parameters so the check holds for
        # every `T` rather than one. A table with a `?` compares names only.
        member_line_of: dict[int, tuple[int, str]] = {}
        for i, (module, name, params, members) in enumerate(tables):
            runtime = f"{ns(module)}.{name}"
            own = [(member, alias) for t, member, alias in own_members if t == i]
            for member, alias in own:
                key = json.dumps(member)
                check.append(f"// {module}::{name}.{member} (a member generic in its own parameters)")
                check.append(f"declare const {alias.lower()}d: S.{alias};")
                check.append(f"declare const {alias.lower()}r: {runtime}[{key}];")
                check.append(f"export const {alias.lower()}a: {runtime}[{key}] = {alias.lower()}d;")
                member_line_of[len(check)] = (i, DECLARED_TO_RUNTIME)
                check.append(f"export const {alias.lower()}b: S.{alias} = {alias.lower()}r;")
                member_line_of[len(check)] = (i, RUNTIME_TO_DECLARED)
            if own:
                runtime = f"Omit<{runtime}, {' | '.join(json.dumps(m) for m, _ in own)}>"
            gen = f"<{', '.join(params)}>" if params else ""
            args = gen[1:-1] if params else ""
            applied = f"<{args}>" if params else ""
            check.append(f"// {module}::{name} (members)")
            if table_complete(members):
                check.append(f"export function m{i}{gen}(d: S.M{i}{applied}, r: {runtime}{applied}): void {{")
                check.append(f"  const a: {runtime}{applied} = d;")
                member_line_of[len(check)] = (i, DECLARED_TO_RUNTIME)
                check.append(f"  const b: S.M{i}{applied} = r;")
                member_line_of[len(check)] = (i, RUNTIME_TO_DECLARED)
                check.append("  void a; void b;")
                check.append("}")
            else:
                names = " | ".join(json.dumps(n) for n, _ in members) or "never"
                any_args = f"<{', '.join('unknown' for _ in params)}>" if params else ""
                check.append(f"type K{i} = {names};")
                check.append(f"declare const kr{i}: keyof {runtime}{any_args};")
                check.append(f"declare const kd{i}: K{i};")
                check.append(f"export const ka{i}: keyof {runtime}{any_args} = kd{i};")
                member_line_of[len(check)] = (i, DECLARED_TO_RUNTIME)
                check.append(f"export const kb{i}: K{i} = kr{i};")
                member_line_of[len(check)] = (i, RUNTIME_TO_DECLARED)
        # G563: each opaque stdlib type is an object, and refused against
        # each primitive both ways.
        opaque_line_of: dict[int, str] = {}
        for i, (m, name) in enumerate(opaque):
            runtime = f"{ns('std/' + m)}.{name}{opaque_args(m, name)}"
            check.append(f"// std/{m}::{name} (opaque, G563)")
            check.append(f"export function o{i}(v: {runtime}, s: string, n: number, g: bigint, b: boolean): void {{")
            check.append("  const obj: object = v;")
            opaque_line_of[len(check)] = f"{m}.{name} is not an object type in runtime/std/{m}.ts"
            check.append("  void obj;")
            for j, prim in enumerate(("string", "number", "bigint", "boolean")):
                var = "sngb"[j]
                check.append("  // @ts-expect-error")
                opaque_line_of[len(check)] = f"tsc accepts a `{m}.{name}` where a `{prim}` is declared"
                check.append(f"  const p{j}: {prim} = v;")
                check.append("  // @ts-expect-error")
                opaque_line_of[len(check)] = f"tsc accepts a `{prim}` where a `{m}.{name}` is declared"
                check.append(f"  const q{j}: {runtime} = {var};")
                check.append(f"  void p{j}; void q{j};")
            check.append("}")
        (dist / "stdlib_check.ts").write_text("\n".join(check) + "\n")

        tsc = subprocess.run(
            ["node", str(ts_dir / "bin/tsc"), "-p", str(dist), "--pretty", "false"],
            cwd=root, capture_output=True, text=True, timeout=600,
        )
        out = tsc.stdout + tsc.stderr

    # Group tsc's output into diagnostics: a located first line plus its
    # indented elaboration.
    failed: dict[tuple[int, str], list[str]] = {}
    member_failed: dict[tuple[int, str], list[str]] = {}
    opaque_failed: dict[str, list[str]] = {}
    stray: list[str] = []
    current: list[str] | None = None
    for line in out.splitlines():
        m = re.match(r"^(.*?)\((\d+),(\d+)\): error (TS\d+): (.*)$", line)
        if m:
            at = int(m.group(2))
            in_check = m.group(1).endswith("stdlib_check.ts")
            where = line_of.get(at) if in_check else None
            member_where = member_line_of.get(at) if in_check else None
            opaque_where = opaque_line_of.get(at) if in_check else None
            if opaque_where is not None:
                current = opaque_failed.setdefault(opaque_where, [])
                current.append(f"{m.group(4)}: {m.group(5)}")
            elif member_where is not None:
                current = member_failed.setdefault(member_where, [])
                current.append(f"{m.group(4)}: {m.group(5)}")
            elif where is None:
                current = stray
                stray.append(line)
            else:
                current = failed.setdefault(where, [])
                current.append(f"{m.group(4)}: {m.group(5)}")
        elif line.strip() and current is not None:
            current.append(line.strip())
        elif line.strip():
            stray.append(line)
    if stray:
        print("tsc reported errors outside the signature bindings, so the check proves nothing:\n")
        print("\n".join(stray))
        return 1
    if tsc.returncode != 0 and not failed and not member_failed and not opaque_failed:
        print("tsc failed without a located error:\n" + out)
        return 1

    mismatches = {(rows[i][0], rows[i][1], d): msg for (i, d), msg in failed.items()}
    sig_of = {(m, n): s for m, n, s, _ in rows}

    unexpected = sorted(set(mismatches) - set(KNOWN))
    fixed = sorted(k for k in KNOWN if k not in mismatches and (k[0], k[1]) in sig_of)
    vanished = sorted(k for k in KNOWN if (k[0], k[1]) not in sig_of)

    for key in sorted(set(mismatches) & set(KNOWN)):
        print(f"known   {key[0]}::{key[1]} ({key[2]}), {KNOWN[key]}")
    for key in unexpected:
        module, name, direction = key
        print(f"\nMISMATCH {module}::{name} ({direction})")
        print(f"  declared: {sig_of[(module, name)]}")
        for msg in mismatches[key]:
            print(f"  {msg}")
    for key in fixed:
        print(f"\nNOW PASSES {key[0]}::{key[1]} ({key[2]}): remove its KNOWN entry ({KNOWN[key]}) and close the gap.")
    for key in vanished:
        print(f"\nNO COMPLETE ROW {key[0]}::{key[1]}: its KNOWN entry ({KNOWN[key]}) checks nothing now.")

    # A member table has no ledger of known mismatches: every one of them
    # was written against the runtime, so any disagreement is new.
    for (i, direction), msg in sorted(member_failed.items()):
        module, name, params, members = tables[i]
        print(f"\nMEMBER MISMATCH {module}::{name} ({direction})")
        for member, sig in members:
            print(f"  declared: {member}: {sig}")
        for line in msg:
            print(f"  {line}")

    for why, msg in sorted(opaque_failed.items()):
        print(f"\nOPAQUE TYPE {why} (G563: the checker refuses this pairing)")
        for line in msg:
            print(f"  {line}")
    if opaque_failed:
        print(f"\n{len(opaque)} opaque stdlib types: {len(opaque_failed)} failure(s).")
        return 1

    checked = len(rows) * 2
    complete_tables = sum(1 for t in tables if table_complete(t[3]))
    if member_failed:
        print(f"\n{len(tables)} member tables ({complete_tables} compared member by member, "
              f"the rest by name): {len(member_failed)} mismatch(es).")
        return 1
    if unexpected or fixed or vanished:
        print(f"\n{len(rows)} complete rows, {checked} directions: "
              f"{len(unexpected)} unexpected mismatch(es), {len(fixed)} known entry(ies) now passing, "
              f"{len(vanished)} known entry(ies) with no row.")
        return 1
    print(f"{len(rows)} complete stdlib rows agree with the runtime in both directions under "
          f"TypeScript {ts_version}, apart from {len(mismatches)} known mismatch(es).")
    print(f"{len(tables)} stdlib member tables agree with their runtime types in both directions "
          f"({complete_tables} member by member, {len(tables) - complete_tables} by member name).")
    print(f"{len(opaque)} opaque stdlib types are object types that tsc refuses against each primitive, both ways.")
    return 0 if loose_ok else 1


if __name__ == "__main__":
    sys.exit(main())
