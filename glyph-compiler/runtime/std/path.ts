// std/path — cross-platform filesystem paths, over node's `path`. Segment
// joining, the directory/base/extension split, and normalization all respect
// the host separator, so the same Glyph code runs on Unix and Windows.

import { type Result, Ok, Err } from "./result";
import { lstatSync, readlinkSync, realpathSync } from "node:fs";
import {
  basename as nodeBasename,
  dirname as nodeDirname,
  extname as nodeExtname,
  isAbsolute as nodeIsAbsolute,
  join as nodeJoin,
  normalize as nodeNormalize,
  relative as nodeRelative,
  resolve as nodeResolve,
  sep,
} from "node:path";

export function join(parts: ReadonlyArray<string>): string {
  return nodeJoin(...parts);
}

export function dirname(p: string): string {
  return nodeDirname(p);
}

export function basename(p: string): string {
  return nodeBasename(p);
}

export function extname(p: string): string {
  return nodeExtname(p);
}

export function is_absolute(p: string): boolean {
  return nodeIsAbsolute(p);
}

export function normalize(p: string): string {
  return nodeNormalize(p);
}

export function relative(from: string, to: string): string {
  return nodeRelative(from, to);
}

// A name from outside the program, kept under a root (G949). `join` does not
// contain: `join([root, "../secret.txt"])` is the file beside the root, as
// node's is. `within` refuses an absolute name, a `..` that leaves the root,
// and, where the path exists, a symbolic link that resolves outside it.

/** Why `within` refused a name. `Other` carries the raw errno of a failure
 * while resolving a link, as `fs.ErrorKind.Other` does. */
export type PathErrorKind =
  | { tag: "Absolute" }
  | { tag: "Escapes" }
  | { tag: "LinkOutside" }
  | { tag: "Other"; code: string };
export type PathError = { kind: PathErrorKind; message: string };

// The three kinds that carry no payload. `Other` carries a `code`.
export const PathErrorKind: {
  readonly Absolute: PathErrorKind;
  readonly Escapes: PathErrorKind;
  readonly LinkOutside: PathErrorKind;
} = {
  Absolute: { tag: "Absolute" },
  Escapes: { tag: "Escapes" },
  LinkOutside: { tag: "LinkOutside" },
};

/**
 * `name` joined under `root`, normalized, or why it would leave the root.
 *
 * The check is made once, when `within` runs. A link planted after it is not
 * caught.
 */
export function within(root: string, name: string): Result<string, PathError> {
  if (nodeIsAbsolute(name)) {
    return Err({ kind: PathErrorKind.Absolute, message: `\`${name}\` is an absolute path, not a name under \`${root}\`` });
  }
  const joined = nodeJoin(root, name);
  const base = nodeResolve(root);
  const full = nodeResolve(joined);
  if (!inside(base, full)) {
    return Err({ kind: PathErrorKind.Escapes, message: `\`${name}\` leaves the root \`${root}\`` });
  }
  // Where the root exists, every part of the path that exists is read
  // through its links, deepest first: the part nearest the name decides
  // where a write or a read would land.
  let real_root: string;
  try {
    real_root = realpathSync(base);
  } catch (e: unknown) {
    if (code_of(e) === "ENOENT") return Ok(joined);
    return Err(other(e));
  }
  for (let at = full; at !== base && inside(base, at); at = nodeDirname(at)) {
    let is_link: boolean;
    try {
      is_link = lstatSync(at).isSymbolicLink();
    } catch (e: unknown) {
      if (code_of(e) === "ENOENT" || code_of(e) === "ENOTDIR") continue;
      return Err(other(e));
    }
    let target: string;
    try {
      target = realpathSync(at);
    } catch (e: unknown) {
      // A dangling link: where it points is where a write would create
      // the file.
      if (!is_link || code_of(e) !== "ENOENT") return Err(other(e));
      try {
        target = nodeResolve(realpathSync(nodeDirname(at)), readlinkSync(at));
      } catch (e2: unknown) {
        return Err(other(e2));
      }
    }
    if (!inside(real_root, target)) {
      return Err({
        kind: PathErrorKind.LinkOutside,
        message: `\`${name}\` resolves through a link to \`${target}\`, outside the root \`${root}\``,
      });
    }
    return Ok(joined);
  }
  return Ok(joined);
}

// Whether `p` is `root` or below it. Both are absolute and normalized.
function inside(root: string, p: string): boolean {
  const rel = nodeRelative(root, p);
  return rel === "" || (rel !== ".." && !rel.startsWith(".." + sep) && !nodeIsAbsolute(rel));
}

function code_of(e: unknown): string {
  return (e as { code?: string } | null)?.code ?? "";
}

function other(e: unknown): PathError {
  const message = (e as { message?: string } | null)?.message ?? String(e);
  return { kind: { tag: "Other", code: code_of(e) }, message };
}
