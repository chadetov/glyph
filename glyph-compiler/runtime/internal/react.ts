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
// - an intrinsic tag is checked against React's own element table;
// - a component's props are checked against its parameter. `P` is bounded by
//   `{}` and the props argument is `P & { key?: never }`, the same shape as
//   React's `Attributes & P`. Both halves are load-bearing. Inferred from the
//   object literal alone, `P` would switch off the excess-property check, so
//   an attribute the component does not declare would pass; and a component
//   whose parameter is `unknown` or an unbounded type parameter would accept
//   any props. `key?: never` also refuses a `key` that arrives inside the
//   props object, which React does not read as the element's key.
//
// `react/jsx-runtime` is in every React from 17 on; `glyph build` refuses an
// older React with a message rather than emitting code that cannot load.
import { jsx, jsxs } from "react/jsx-runtime";
import type { JSX, JSXElementConstructor, Key, ReactElement } from "react";

export function __glyph_el<K extends keyof JSX.IntrinsicElements>(
  type: K,
  props: JSX.IntrinsicElements[K],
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

export function __glyph_els<K extends keyof JSX.IntrinsicElements>(
  type: K,
  props: JSX.IntrinsicElements[K],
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
