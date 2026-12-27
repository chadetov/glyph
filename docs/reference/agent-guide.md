# Glyph: the core guide for agents

Glyph is a statically typed language that compiles to TypeScript. It reads like
TypeScript and is stricter on purpose. This is what `glyph llms` prints: how to
work, which compiler tool to ask when, the rules that trip people most, and the
common errors. The full reference is split into topics at the end.

## How to work

1. **Orient.** Ask the compiler for the map instead of reading files whole.
   `glyph_map` (`glyph query map`) lists every module with its imports and its
   exports' names, one line per module. Names first; ask `glyph_exports` for
   the signatures of the module you will touch. Open a file when you are about
   to edit it.
2. **Ask before you change a declaration.** Run `glyph_plan` with the change
   you intend (`glyph query plan --entity orders::Status --change add_variant
   --variant Refunded`). It lists every site, in the order to edit them, and
   names the query behind each. Read the `ABSORBS` sites first: they keep
   compiling and stop being right. Run the named query to see more of one
   site: `glyph_impact` for the verdict, `glyph_variants` for a `match`,
   `glyph_implementations` for a value that implements a type, `glyph_calls`
   for a caller, `glyph_references` for every use.
3. **Edit.** For a rename, new variant, new member, or added or removed
   parameter, `glyph_refactor` writes the plan's edits for you; fill each
   `todo` it leaves.
4. **After every edit, call `glyph_verify` on the files you changed.**
   `glyph query verify --path src/orders.glyph` is the same call. It checks
   those files and every module that imports them, so a caller you broke
   elsewhere shows up now, within a second. `summary.clean` says whether
   to move on. Each diagnostic carries a `code`, a `help` line and `cause`
   (the declaration at fault, as `module::name`). When the repair reaches
   past the site, `next` holds the query that lists the other sites (every
   `match` over a union, every caller of a function). Run it before you
   edit. `glyph check src/orders.glyph --no-tsc --agent` adds the
   constraints the repair has to keep, and `glyph --explain <code>` gives
   the long form.
5. **Finish with the full check.** When verify is clean, run `glyph check`
   on the project. It adds `tsc --strict` on the emitted TypeScript and runs
   the `@example` tests.

`glyph mcp` serves the tools below over MCP; the `.mcp.json` that `glyph init`
writes registers it. A tool's relative path resolves against the project root
the server reports at connect. Without an MCP client, `glyph query <verb>` asks
the same tool and prints the same JSON, and its `--path` is relative to the
shell's current directory:

```sh
glyph query impact --entity orders::Status --change add_variant --variant Refunded
```

## The tools

<!-- glyph:tools -->

## The language on one page

```glyph
module orders

import std/array

pub type Status =
  | Pending
  | Paid({ transaction_id: string })
  | Cancelled

pub type Order = {
  id: string,
  total: number,
  status: Status,
  note?: string,
}

pub fn label(o: Order) -> string {
  return match o.status {
    Pending => "pending",
    Paid({ transaction_id }) => "paid ${transaction_id}",
    Cancelled => "cancelled",
  }
}

pub fn parse_total(s: string) -> Result<number, string> {
  let n = number.parse(s)?
  return match n >= 0 {
    true => Ok(n),
    false => Err("negative total: ${s}"),
  }
}

pub fn first_paid(orders: Array<Order>) -> Option<Order> {
  return array.find(orders, fn(o) -> bool { return label(o) != "pending" })
}

pub fn sum(orders: Array<Order>) -> number {
  let total = 0
  for o in orders {
    mut total = total + o.total
  }
  return total
}

pub fn make(id: string) -> Order {
  let o: Order = {
    id: id,
    total: 0,
    status: Pending,
  }
  return o
}
```

- **Modules and imports.** Every file starts with `module <name>`. Import a
  sibling file by its module name (`import orders`, then `orders.make("a")`)
  and the stdlib by path (`import std/array`). A named import brings names in
  bare: `import orders { Order, Paid }`. Write both lines to have both. There
  are no relative paths and no `node:` prefix. Only `pub` declarations are
  visible to other modules.
- **`match` is the only conditional.** There is no `if`, `else` or `while`.
  Branch on a `bool` with `match c { true => a, false => b, }`. Every arm ends
  with a comma, the last one included, and so does every record field.
- **A `match` over a union names every variant** (E0200). An `else` arm is a
  catch-all, and on your own union it hides the next variant someone adds, so
  name the variants.
- **Mutation is a statement that starts with `mut`.** `let` binds a name and
  `mut` changes it: `mut x = e`, `mut o.status = Pending`, `mut m[k] = v`,
  `mut xs.push(v)`. `x = e` alone is E0008, and `xs.push(v)` without `mut` is
  E0240. There is no `mut` parameter or field modifier, and `const` is for
  module-level values that never change.
- **Records.** A literal takes its type from the annotation, the parameter or
  the return type: `let o: Order = { id: id, ... }`. There is no
  `Order { ... }` form, no shorthand `{ id }`, and no `as` cast. Validate
  unknown data with `Order.parse(v)`, which returns a `Result`. `==` compares
  values, not references. Comparing two types that can never be equal is
  E0270.
- **Tagged unions.** One variant per `|` line. A variant carries at most one
  payload, and a payload with fields is a record: construct it as
  `Paid({ transaction_id: "t1" })` and match it as `Paid({ transaction_id })`.
- **`Result` and `Option`** need no import: `Ok`, `Err`, `Some`, `None`.
  `e?` unwraps an `Ok` or returns the `Err`, only inside a function that
  returns a `Result` with the same error type. `Option` has no methods: `match`
  it, or use `option.unwrap_or(o, d)` from `std/option`. A lookup that can miss
  returns an `Option` (`array.find`, `array.get`); `xs.find(f)` and `xs.at(i)`
  are E0242.
- **No null in Glyph's own types.** `Nullable<T>` is for values that cross a
  boundary. A field declared `note?: string` is read with a default
  (`o.note ?? ""`) or through `option.from_optional(o.note)`.
- **Spelling.** `bool`, not `boolean`. `&&`, `||` and `!` take `bool` only.
  Strings interpolate with `"${x}"`. `${x}` and `+` with a string take only
  text-like values: a record, a union or an `Option` there is E0237. Read the
  field you mean. One statement per line, no `;`. A line that starts with `(`
  or `[` starts a new expression.
- **Functions.** `fn name(a: T) -> R { ... }`. The last expression is the
  return value, and `return` is optional. A lambda is
  `fn(n: number) -> number { n * 2 }`. Every call to an `async fn` needs
  `await` (E0238).
- **Loops.** `for x in xs`, `for i, x in xs`, `for k, v in record`, and
  `loop { ... }` left with `break`.
- **Entry point.** `fn main(argv: Array<string>) -> number`, which returns the
  exit code. It may be `async`.

## Ten common errors

Each line is the code, what usually caused it, and the fix. `glyph fix` applies
the repairs the compiler can settle on its own.

- **E0002** expected a different token. Usually TypeScript syntax Glyph
  rejects: `{ id }` shorthand or a missing trailing comma. The `help` names
  what was expected.
- **E0006** `if`/`else`. Rewrite it as `match cond { true => .., false => .., }`.
- **E0008** assignment without `mut`. Write `mut x = e`, or `let x = e` for a
  new binding.
- **E0013** a second statement on the same line. Often `Order { id: "a" }`
  (write the literal alone and annotate the binding) or `x as Order` (write
  `Order.parse(x)`).
- **E0103 / E0105** a name that does not resolve, or a module that does not
  export it. Check the import lines, `bool` for `boolean`, and `import orders`
  before `orders.f()`. `glyph_symbols` finds where a name is declared;
  `glyph_exports` lists what a module offers. Mark your own declaration `pub`.
- **E0200** a `match` that misses variants. Add one arm per entry in
  `missing_variants`, written from the `construct` strings `glyph_symbol`
  gives for the union. Adding `else` silences the error and loses the check.
- **E0204 / E0211** a type mismatch, or an argument of the wrong type. Compare
  `expected` and `actual`. `glyph_symbol` on the callee shows its parameters,
  and `glyph_assignable` says whether one type fits another.
- **E0210** a field the record does not declare. `alternatives` lists the real
  fields. A one-character typo is repaired by `glyph fix`.
- **E0240 / E0241** a call that changes its receiver needs `mut`
  (`mut xs.push(v)`), and a call that returns a new value must not have it
  (`mut xs = xs.concat(ys)`).
- **E0238** a call to an `async fn` that nothing awaits. Write `await f()`.

## More

- `glyph llms --list-topics` lists the topics of the full reference with their
  sizes, and `glyph llms --topic std/array` prints one.
- `glyph llms --full` prints the whole reference. Ask for a topic instead when
  you know which one you need.
- Over MCP the same text is a resource: `glyph://guide` is this guide and
  `glyph://guide/<topic>` is one topic.
- `glyph --explain E0200` explains one code, and `glyph llms --json` is the
  reference as data.

<!-- glyph:topics -->
