# Security checklist for the standard library

Every item of this checklist is a set of tests here, run under `tsx --test`
against the runtime. The run cache tests run the compiler.

| Item | Tests (name prefix, file) |
|---|---|
| No exception text in a 500 body (#365) | `500:` in `http.test.ts` |
| Message and body size limits (#416) | `body limit:` and `header limit:` in `http.test.ts`, `message limit:` and `handshake limit:` in `websocket.test.ts` |
| Path traversal in `fs` | `traversal:` in `fs.test.ts` |
| Symlinks, in `fs` and the run cache (#425) | `symlinks:` in `fs.test.ts` and `cache.test.ts`, `cache permissions:` in `cache.test.ts` |
| Header injection (CR and LF in header values) | `header injection:` in `http.test.ts` |
| Read timeouts (a slow client) | `read timeout:` in `http.test.ts` and `websocket.test.ts` |

## The bar

**Every item has its tests, and every test passes.** The known-failure list,
`known-failures.json`, is empty at the bar. An item that cannot be made safe by
default is ruled in writing, and its test then checks the ruled behaviour.

Today four tests are known failures, each naming its gap (G948 to G951): the `std/fetch` client reads a response
body of any size, `std/fs` has no way to keep an untrusted name under a root,
a write follows a symlink planted at its path, and the WebSocket server has no
read timeout.

```sh
python3 scripts/check_stdlib_security.py
```

CI runs it after the workspace tests, and so does `scripts/check_release.py`.
`GLYPH_BIN` names the compiler the run cache tests use.

## Known failures

A failing item is a `known("<slug>", name, fn)` test (the helper is in
`../stdlib-runtime/ts/harness.ts`). It passes while `fn` fails, and fails once
`fn` passes, so a fix has to delete the entry from `known-failures.json` and
turn the test into a plain one. The list only shrinks: the checker holds it
under the set it landed with.
