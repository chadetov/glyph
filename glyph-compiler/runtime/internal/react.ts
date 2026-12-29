// The element constructors JSX lowers to (D86). Internal: the resolver does
// not seed this module, so a Glyph program cannot import it, and it is written
// into a build only when an emitted module renders an element.
//
// An element is emitted the way TypeScript's `react-jsx` transform emits it:
// the children inside the props object (one child as `children: x`, two or
// more written children as `children: [a, b]` through `jsxs`, which marks them
// static so React does not ask them for keys), and `key` as the third
// argument. `react/jsx-runtime` types its `props` parameter as `unknown`, so
// calling it directly would let `tsc` accept any props at all. These wrappers
// put the types back:
//
// - an intrinsic tag is checked against React's own element table, read
//   through `ComponentProps`, and takes any `data-*` attribute beside it. The
//   table has none: TypeScript lets a hyphenated name through in TSX syntax
//   only, and these are object literals;
// - a component's props are checked against its parameter. `P` is bounded by
//   `{}` and the props argument is `P & { key?: never }`, the same shape as
//   React's `Attributes & P`. Both halves are load-bearing. Inferred from the
//   object literal alone, `P` would switch off the excess-property check, so
//   an attribute the component does not declare would pass; and a component
//   whose parameter is `unknown` or an unbounded type parameter would accept
//   any props. `key?: never` also refuses a `key` that arrives inside the
//   props object, which React does not read as the element's key.
//
// The file names only types every supported `@types/react` declares, 17
// through 19 (G714). `@types/react` before 18.2.59 types `react/jsx-runtime`
// with no `jsx` or `jsxs`, and 19 has no global `JSX`, so the runtime is
// imported as a namespace and given a local typed view, and the intrinsic
// table is reached through `ElementType` and `ComponentProps`.
//
// `react/jsx-runtime` is in every React from 16.14 on; a build against an
// older React is refused with a message rather than emitting code that
// cannot load.
import * as runtime from "react/jsx-runtime";
import type { ComponentProps, ElementType, JSXElementConstructor, Key, ReactElement } from "react";

type Create = (type: unknown, props: unknown, key?: Key) => ReactElement;
const jsx: Create = (runtime as unknown as { jsx: Create }).jsx;
const jsxs: Create = (runtime as unknown as { jsxs: Create }).jsxs;

// The tags React's DOM element table names, `"div"`, `"input"` and the rest.
type Intrinsic = Extract<ElementType, string>;

type DataAttributes = { [name: `data-${string}`]: unknown };

export function __glyph_el<K extends Intrinsic>(
  type: K,
  props: ComponentProps<K> & DataAttributes,
  key?: Key,
): ReactElement;
export function __glyph_el<P extends {}>(
  type: JSXElementConstructor<P>,
  props: P & { key?: never },
  key?: Key,
): ReactElement;
export function __glyph_el(type: any, props: any, key?: Key): ReactElement {
  return jsx(type, props, key);
}

export function __glyph_els<K extends Intrinsic>(
  type: K,
  props: ComponentProps<K> & DataAttributes,
  key?: Key,
): ReactElement;
export function __glyph_els<P extends {}>(
  type: JSXElementConstructor<P>,
  props: P & { key?: never },
  key?: Key,
): ReactElement;
export function __glyph_els(type: any, props: any, key?: Key): ReactElement {
  return jsxs(type, props, key);
}
