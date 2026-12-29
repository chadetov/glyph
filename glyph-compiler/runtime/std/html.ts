// std/html — text that goes into HTML.
//
// `escape` writes the five characters HTML gives a meaning to as entities, so
// text from a user, a file or a request can be put into a page, inside an
// element or a quoted attribute, and is shown as text rather than read as
// markup. `http.html` serves its body as written, so the page a program builds
// escapes each piece of text it did not write itself.

export function escape(text: string): string {
  return text.replace(/[&<>"']/g, (c) => ENTITIES[c]);
}

const ENTITIES: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};
