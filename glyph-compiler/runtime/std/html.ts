// std/html — text that goes into HTML.
//
// A page `http.html` serves is an `Html`, built here: `text` escapes the five
// characters HTML gives a meaning to, so text from a user, a file or a request
// is shown as text rather than read as markup; `raw` inserts markup the program
// trusts by an explicit step; `markup` takes markup the program writes, whose
// text is a constant; `join` puts pieces together. A `string` is not an
// `Html`, so text cannot reach a page without passing through one of these.
//
// `escape` writes the same entities into a `string`, for HTML built outside
// `http.html`.

import { expose, type Trusted } from "./taint";

// A piece of a page. Opaque: built by `text`, `raw`, `markup` and `join`, and
// served by `http.html`.
export type Html = { readonly __html: unique symbol };

function make(markup: string): Html {
  return Object.freeze({ markup }) as unknown as Html;
}

function contents(h: Html): string {
  return (h as unknown as { readonly markup: string }).markup;
}

export function escape(text: string): string {
  return text.replace(/[&<>"']/g, (c) => ENTITIES[c]);
}

// `s` as text in a page: `& < > " '` written as entities, so it is safe inside
// an element and inside a quoted attribute value.
export function text(s: string): Html {
  return make(escape(s));
}

// Markup the program writes. The type is a `string`; the checker holds it to
// the constant rule (D52), so its text is fixed when the program is written.
export type Markup = string;

// Markup written in the program, inserted as written. Its text is a constant,
// so it needs no trust step: text decided at run time goes through `text` or
// `raw` instead.
export function markup(s: Markup): Html {
  return make(s);
}

// Markup inserted as written. The program trusts it by an explicit step
// (`taint.sanitize` or `taint.trust_unchecked`), so every such insertion is
// one search away.
export function raw(t: Trusted<string>): Html {
  return make(expose(t));
}

// The pieces in order, as one.
export function join(parts: ReadonlyArray<Html>): Html {
  return make(parts.map(contents).join(""));
}

const ENTITIES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};
