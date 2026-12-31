// std/regex — regular expressions over the JavaScript engine.
//
// A pattern is a `Pattern`: a string whose text is fixed when the program is
// written. The checker holds every pattern argument to that rule (E0239, D52)
// and compiles each constant pattern when checking (E0276), so a checked
// program never meets a constant pattern that throws. `escape(text)` is a
// pattern that matches exactly `text`, whatever it holds.
//
// A pattern decided at run time is compiled by `from_trusted`, which takes a
// `Trusted<string>` and answers a `Result`: a pattern that does not compile is
// an `Err`, never a throw. The `*_with` functions take the `Regex` it hands
// back in the pattern's place.
//
// `replace_all` inserts its replacement as written. A replacement that uses
// `$&`, `$1` or `$$` is a `Template`, constant like a pattern, and goes through
// `replace_all_template`.
//
// Every function is stateless (a fresh `RegExp` per call), so there is no
// shared `lastIndex` surprise. `find_all` and `replace_all` are global;
// `captures` returns the capture groups of the first match and `captures_all`
// returns them for every match.

import { type Result, Ok, Err } from "./result";
import { expose, type Trusted } from "./taint";

// A pattern written in the program. The type is a `string`; the constant rule
// is the checker's.
export type Pattern = string;

// A replacement read as a template: `$&` is the match, `$1` a group and `$$`
// one dollar sign. The type is a `string`; the constant rule is the checker's.
export type Template = string;

// A pattern compiled by `from_trusted`. Opaque: it is passed to the `*_with`
// functions and nowhere else.
export type Regex = { readonly __regex: unique symbol };

// Why `from_trusted` refused a pattern: the engine's `SyntaxError` message.
export type RegexError = { message: string };

// The pattern text a `Regex` holds.
function source(r: Regex): string {
  return (r as unknown as { readonly pattern: string }).pattern;
}

export function matches(pattern: Pattern, text: string): boolean {
  return new RegExp(pattern).test(text);
}

export function find_all(pattern: Pattern, text: string): Array<string> {
  return Array.from(text.matchAll(new RegExp(pattern, "g")), (m) => m[0]);
}

export function find_first(pattern: Pattern, text: string): string {
  const m = new RegExp(pattern).exec(text);
  return m ? m[0] : "";
}

// The capture groups of the first match (group 1 onward), or an empty array.
export function captures(pattern: Pattern, text: string): Array<string> {
  const m = new RegExp(pattern).exec(text);
  return m ? m.slice(1).map((g) => g ?? "") : [];
}

// The capture groups of every match: one inner array per match, holding groups 1
// onward. `captures` is the first match; this is all of them, and the two follow
// the same two conventions, which both differ from `String.prototype.matchAll`.
// The whole match is not included (matchAll puts it at index 0), so group 1 is at
// index 0. And a group that did not participate is `""` rather than `undefined`,
// so an empty capture and an absent one read the same; a scanner that decides
// which alternation branch fired by asking which group is non-empty cannot use
// this. The outer array is empty when nothing matched.
export function captures_all(pattern: Pattern, text: string): Array<Array<string>> {
  return Array.from(text.matchAll(new RegExp(pattern, "g")), (m) =>
    m.slice(1).map((g) => g ?? ""),
  );
}

// Every match replaced by `replacement` exactly as written: a `$` in it is a
// dollar sign. A replacer function's return value is not read as a template.
export function replace_all(
  pattern: Pattern,
  text: string,
  replacement: string,
): string {
  return text.replace(new RegExp(pattern, "g"), () => replacement);
}

// Every match replaced by `template`, which JavaScript reads as a template:
// `$&` is the match, `$1` a group and `$$` one dollar sign. The template is
// written in the program.
export function replace_all_template(
  pattern: Pattern,
  text: string,
  template: Template,
): string {
  return text.replace(new RegExp(pattern, "g"), template);
}

// The same as `replace_all`: the replacement is inserted as written.
export function replace_all_literal(
  pattern: Pattern,
  text: string,
  replacement: string,
): string {
  return text.replace(new RegExp(pattern, "g"), () => replacement);
}

// `text` as a pattern that matches exactly that text: every character a
// pattern gives a meaning to is escaped with a backslash, so
// `regex.matches(regex.escape(s), t)` asks whether `t` contains `s`.
export function escape(text: string): Pattern {
  return text.replace(/[.*+?^${}()|[\]\\\/-]/g, "\\$&");
}

export function split(pattern: Pattern, text: string): Array<string> {
  return text.split(new RegExp(pattern));
}

// A pattern decided at run time, compiled. The text is trusted by an explicit
// step (`taint.sanitize` or `taint.trust_unchecked`), and one that does not
// compile is an `Err` holding the engine's message.
export function from_trusted(pattern: Trusted<string>): Result<Regex, RegexError> {
  const text = expose(pattern);
  try {
    new RegExp(text);
  } catch (e) {
    return Err({ message: e instanceof Error ? e.message : String(e) });
  }
  return Ok(Object.freeze({ pattern: text }) as unknown as Regex);
}

export function matches_with(r: Regex, text: string): boolean {
  return matches(source(r), text);
}

export function find_all_with(r: Regex, text: string): Array<string> {
  return find_all(source(r), text);
}

export function find_first_with(r: Regex, text: string): string {
  return find_first(source(r), text);
}

export function captures_with(r: Regex, text: string): Array<string> {
  return captures(source(r), text);
}

export function captures_all_with(r: Regex, text: string): Array<Array<string>> {
  return captures_all(source(r), text);
}

export function replace_all_with(r: Regex, text: string, replacement: string): string {
  return replace_all(source(r), text, replacement);
}

export function replace_all_template_with(r: Regex, text: string, template: Template): string {
  return replace_all_template(source(r), text, template);
}

export function replace_all_literal_with(r: Regex, text: string, replacement: string): string {
  return replace_all_literal(source(r), text, replacement);
}

export function split_with(r: Regex, text: string): Array<string> {
  return split(source(r), text);
}
