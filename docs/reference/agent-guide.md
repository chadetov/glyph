# Glyph: the core guide for agents

Glyph is a statically typed language that compiles to TypeScript. It reads like
TypeScript and is stricter on purpose. This is what `glyph llms` prints: how to
work, the rules that cause most errors, and the ten common errors. Before you
write new code, read `glyph llms --topic language`, the language on one page.

## How to work

1. **Orient.** `glyph_map` lists every module with its imports and its
   exports' names. Open a file when you are about to edit it.
2. **Plan the change.** `glyph_plan` with the change you intend
   (`{"entity": "orders::Status", "change": "add_variant", "variant":
   "Refunded"}`) lists every site to edit, in order. Read the `ABSORBS` sites
   first: they keep compiling and stop being right.
3. **Edit.** For a rename, a new variant or member, or a parameter change,
   `glyph_refactor` writes the plan's edits as a patch; fill each `todo`.
   `glyph_symbol` gives a type's fields, variants and parameters.
4. **After each edit, call `glyph_verify` with the files you changed:**
   `{"paths": ["src/orders.glyph"]}`. It checks them and every module that
   imports them. Each diagnostic has a `code`, a `help` line, and a `next`
   query when the repair reaches other sites.
5. **The project's own validation still comes last:** `glyph check` (adding
   `tsc --strict` and the `@example` tests), or the project's own command.

`glyph_query` runs any other tool: `{"tool": "glyph_impact", "arguments":
{...}}`. `glyph llms --json` holds every tool's manual. Without an MCP client,
`glyph query <verb>` prints the same JSON.

## Rules that cause errors

```glyph
module orders

pub type Status =
  | Pending
  | Paid({ transaction_id: string })

pub type Order = {
  id: string,
  status: Status,
}

pub fn label(o: Order) -> string {
  return match o.status {
    Pending => "pending",
    Paid({ transaction_id }) => "paid ${transaction_id}",
  }
}

pub fn make(id: string) -> Order {
  let o: Order = {
    id: id,
    status: Pending,
  }
  return o
}
```

- A file starts with `module <name>`. Import a sibling by its module name
  (`import orders`, then `orders.make("a")`), the stdlib by path
  (`import std/array`). No relative paths. Only `pub` names leave a module.
- `match` is the only conditional: `match c { true => a, false => b, }`. A
  `match` over a union names every variant.
- Every arm and record field ends with a comma, the last one included. One
  statement per line, no `;`.
- Change a binding, field or array only through `mut`: `mut x = e`,
  `mut o.status = Pending`, `mut xs.push(v)`.
- A record literal takes its type from an annotation, a parameter or the
  return type. No `Order { ... }`, no `{ id }` shorthand, no `as`: check
  unknown data with `Order.parse(v)`.
- `Result` and `Option` need no import. `e?` unwraps an `Ok` inside a function
  returning a `Result`. `Option` has no methods: `match` it.
- `bool`, not `boolean`. Lambdas are `fn(n: number) -> number { n * 2 }`.
  Call an `async fn` with `await`.

## Ten common errors

Code, usual cause, fix. `glyph fix` applies the repairs the compiler settles
on its own.

- **E0002** TypeScript syntax: `{ id }` shorthand or a missing trailing comma.
- **E0006** `if`/`else`. Write `match cond { true => .., false => .., }`.
- **E0008** assignment without `mut`. Write `mut x = e`, or `let x = e`.
- **E0013** two statements on one line. Often `Order { id: "a" }` (annotate
  the binding instead) or `x as Order` (`Order.parse(x)`).
- **E0103 / E0105** a name that does not resolve, or a module that does not
  export it. Check the imports, `bool` for `boolean`, and `pub`.
- **E0200** a `match` missing variants. Add one arm per `missing_variants`
  entry; `glyph_symbol` gives each `construct` string.
- **E0204 / E0211** a type mismatch, or an argument of the wrong type. Compare
  `expected` and `actual`.
- **E0210** a field the record does not declare. `alternatives` lists the real
  fields.
- **E0240 / E0241** a call that changes its receiver needs `mut`
  (`mut xs.push(v)`); one that returns a new value must not have it.
- **E0238** a call to an `async fn` that nothing awaits. Write `await f()`.

## More

`glyph llms --topic std/array` prints one topic, and `glyph llms
--list-topics` lists them with their sizes; over MCP a topic is
`glyph://guide/<topic>`. `glyph --explain E0200` explains one code.

<!-- glyph:topics -->
