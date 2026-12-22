// tsc --strict accepts this. `??` binds looser than `===`, so the default is
// `fallback === "x"`, a boolean, and `isX` is `string | boolean`. The author
// meant `(r?.asOf ?? fallback) === "x"`, which is `false` here.
type Rate = { asOf: string };

function label(r: Rate | null, fallback: string): string {
  // show
  const isX = r?.asOf ?? fallback === "x";
  // end show
  return String(isX);
}

console.log(label({ asOf: "2024" }, "none"));
