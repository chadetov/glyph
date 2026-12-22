// tsc --strict accepts this. `ann.middle` is `string | undefined`, and the copy
// stores it under the key `middle` even when Ann has none. The guard below is
// the check Glyph generates for `User` (D45): a key that is present must hold
// a string. It refuses the copy built from a valid `User`.
type User = { name: string; middle?: string };

function isUser(v: Record<string, unknown>): boolean {
  if (typeof v["name"] !== "string") return false;
  if ("middle" in v && typeof v["middle"] !== "string") return false;
  return true;
}

const ann: User = { name: "Ann" };
// show
const copy: User = { name: ann.name, middle: ann.middle };
console.log(isUser(copy));
// end show
