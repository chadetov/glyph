# Glyph: the core guide for agents

Glyph is a statically typed language that compiles to TypeScript. It reads like
TypeScript and is stricter on purpose. This is what `glyph llms` prints: how to
work, the language on one page, and the common errors.

## How to work

1. **Orient.** `glyph_map` lists every module with its imports and its
   exports' names, one line each. Open a file when you are about to edit it.
2. **Plan the change.** Call `glyph_plan` with the change you intend
   (`{"entity": "orders::Status", "change": "add_variant", "variant":
   "Refunded"}`). It lists every site to edit, in order, with the query
   behind each. Read the `ABSORBS` sites first: they keep compiling and stop
   being right.
3. **Edit.** For a rename, new variant, new member, or added or removed
   parameter, `glyph_refactor` writes the plan's edits as a patch; fill each
   `todo` it leaves. Both answers end with `next`, the `glyph_verify` call
   for their files. `glyph_symbol` gives a type's fields, variants and
   parameters before you write a call or a `match`.
4. **After each edit, call `glyph_verify` with the files you changed:**
   `{"paths": ["src/orders.glyph"]}`, or `glyph query verify --path
   src/orders.glyph` from the shell. It is the cheap check, within a second:
   those files and every module that imports them. `summary.clean` says
   whether to move on. Each diagnostic carries a `code`, a `help` line and
   `cause`; `next` holds the query that lists the other sites when the
   repair reaches past this one.
5. **The project's own validation still comes last.** Run `glyph check`
   (adding `tsc --strict` and the `@example` tests), or the command the
   project uses to validate.

`glyph mcp` lists six tools: those five and `glyph_query`, which runs any
other tool: `{"tool": "glyph_impact", "arguments": {...}}`. Each tool's schema
says when to call it, and `glyph llms --json` holds every tool's manual.
Without an MCP client, `glyph query <verb>` asks the same tool and prints the
same JSON, with `--path` relative to the shell's current directory.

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

- **Modules.** Every file starts with `module <name>`. Import a sibling by
  its module name (`import orders`, then `orders.make("a")`) and the stdlib by
  path (`import std/array`). `import orders { Order, Paid }` brings names in
  bare. No relative paths, no `node:` prefix. Only `pub` names are visible
  outside.
- **`match` is the only conditional.** No `if`, `else` or `while`: write
  `match c { true => a, false => b, }`. Every arm and every record field ends
  with a comma, the last one included.
- **A `match` over a union names every variant** (E0200). An `else` arm on
  your own union hides the next variant someone adds.
- **Mutation starts with `mut`:** `mut x = e`, `mut o.status = Pending`,
  `mut m[k] = v`, `mut xs.push(v)`. `x = e` is E0008 and `xs.push(v)` without
  `mut` is E0240. `const` is for module-level values.
- **Records.** A literal takes its type from the annotation, the parameter or
  the return type. There is no `Order { ... }` form, no `{ id }` shorthand and
  no `as` cast; validate unknown data with `Order.parse(v)`, a `Result`. `==`
  compares values. Comparing types that can never be equal is E0270.
- **Tagged unions.** One variant per `|` line, at most one payload each.
  Construct `Paid({ transaction_id: "t1" })`, match `Paid({ transaction_id })`.
- **`Result` and `Option`** need no import (`Ok`, `Err`, `Some`, `None`). `e?`
  unwraps an `Ok` or returns the `Err`, inside a function returning a `Result`
  with the same error type. `Option` has no methods: `match` it or use
  `option.unwrap_or(o, d)`. A lookup that can miss returns an `Option`
  (`array.find`, `array.get`); `xs.find(f)` and `xs.at(i)` are E0242.
- **No null in Glyph's own types.** `Nullable<T>` is for boundary values. Read
  `note?: string` as `o.note ?? ""` or `option.from_optional(o.note)`.
- **Spelling.** `bool`, not `boolean`. `&&`, `||` and `!` take `bool` only.
  `"${x}"` and `+` with a string take only text-like values; a record, union
  or `Option` there is E0237. One statement per line, no `;`.
- **Functions.** `fn name(a: T) -> R { ... }`; a lambda is
  `fn(n: number) -> number { n * 2 }`. Every call to an `async fn` needs
  `await` (E0238). Loops are `for x in xs`, `for i, x in xs`,
  `for k, v in record` and `loop { ... }` with `break`.
- **Entry point.** `fn main(argv: Array<string>) -> number` returns the exit
  code, and may be `async`.

## Ten common errors

Each line is the code, the usual cause, and the fix. `glyph fix` applies the
repairs the compiler can settle on its own.

- **E0002** an unexpected token, usually TypeScript syntax: `{ id }` shorthand
  or a missing trailing comma. The `help` names what was expected.
- **E0006** `if`/`else`. Write `match cond { true => .., false => .., }`.
- **E0008** assignment without `mut`. Write `mut x = e`, or `let x = e`.
- **E0013** a second statement on one line. Often `Order { id: "a" }` (write
  the literal alone and annotate the binding) or `x as Order`
  (`Order.parse(x)`).
- **E0103 / E0105** a name that does not resolve, or a module that does not
  export it. Check the imports, `bool` for `boolean`, and `pub` on your own
  declaration. `glyph_symbols` finds a name; `glyph_exports` lists a module.
- **E0200** a `match` missing variants. Add one arm per `missing_variants`
  entry, from the `construct` strings `glyph_symbol` gives. `else` silences
  the error and loses the check.
- **E0204 / E0211** a type mismatch, or an argument of the wrong type. Compare
  `expected` and `actual`; `glyph_symbol` on the callee shows its parameters.
- **E0210** a field the record does not declare. `alternatives` lists the real
  fields.
- **E0240 / E0241** a call that changes its receiver needs `mut`
  (`mut xs.push(v)`), and one that returns a new value must not have it.
- **E0238** a call to an `async fn` that nothing awaits. Write `await f()`.

## More

`glyph llms --topic std/array` prints one topic of the full reference, and
`glyph llms --list-topics` lists them with their sizes; over MCP a topic is
`glyph://guide/<topic>`. `glyph --explain E0200` explains one code.

<!-- glyph:topics -->
