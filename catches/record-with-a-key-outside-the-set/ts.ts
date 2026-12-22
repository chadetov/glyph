// tsc --strict accepts this. An object literal with an extra key is refused
// only while it is fresh; once it sits in a variable, the extra key passes
// into a `Record<Currency, number>`. TypeScript types `Object.keys` as
// `string[]`, so `keys` casts it to `K[]`; that cast mirrors what Glyph's
// `record.keys` returns for a literal key (D30). The key list then hands out
// "JPY" typed as a `Currency`, and the exhaustive switch has no case for it.
type Currency = "EUR" | "USD";

function digits(c: Currency): number {
  switch (c) {
    case "EUR":
      return 2;
    case "USD":
      return 2;
  }
}

function keys<K extends string>(r: Record<K, number>): K[] {
  return Object.keys(r) as K[];
}

// show
const loaded = { EUR: 2, USD: 2, JPY: 0 };
const table: Record<Currency, number> = loaded;
for (const c of keys(table)) {
  console.log(c, digits(c));
}
// end show
