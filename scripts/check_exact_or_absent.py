#!/usr/bin/env python3
"""The rule that outranks every other requirement, with something behind it.

Every edge is exact or absent, and absence of an edge means absence of a
relation, never "analysis did not reach here."

A rule stated in a document is a rule until somebody is in a hurry. This drives
the impact surface against a corpus of deliberately degenerate projects and
asserts that none of them produces a manufactured answer. The failure it exists
to catch is not a crash. It is a confident, well-formed reply that reads as a fact and is
not one: a site claimed as proven when the compiler could not key it, a partial
list shaped exactly like a complete one, an empty result standing in for a
question that does not apply.

The corpus was probed against the compiler before these expectations were
written, so what is asserted here is what the compiler actually does, not what
the design hoped it did. Two cases came back wrong on the first pass and were
recorded as KNOWN rather than quietly dropped: an expectation removed to make a
suite green is the exact dishonesty this file exists to prevent. Both have since
been fixed and promoted, G189 and then G190, and KNOWN is empty.

A KNOWN case that starts passing is reported too. It means somebody fixed it,
and the entry should be promoted to a hard assertion in the same change.
"""
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
CORPUS = ROOT / "tests" / "exact-or-absent"
# CI runs this against the debug build it already made and names it in
# `GLYPH_BIN`; locally it reads the release build.
BIN = pathlib.Path(os.environ["GLYPH_BIN"]) if os.environ.get("GLYPH_BIN") else (
    ROOT / "glyph-compiler" / "target" / "release" / "glyph"
)


def ask(project: pathlib.Path, path: str, name: str, proposed: str = "") -> dict:
    """One glyph_variants call. Returns {'error': str} or the answer.

    With `proposed` the call is the change form: the answer states a
    consequence per site instead of a state.
    """
    arguments = {"path": path, "name": name}
    if proposed:
        arguments["proposed_variant"] = proposed
    return call(project, "glyph_variants", arguments)


def call(project: pathlib.Path, tool: str, arguments: dict):
    """One MCP tool call over stdio. Returns the parsed answer, or
    {'error': str} for a refusal."""
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "exact-or-absent", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": tool, "arguments": arguments}},
    ]
    # `--all-tools` lists every tool by name, so each is called the way the
    # full listing calls it; the default listing reaches the same answers
    # through `glyph_query`, and the suite holds the two equal.
    proc = subprocess.run(
        [str(BIN), "mcp", "--all-tools"],
        input="".join(json.dumps(r) + "\n" for r in reqs),
        capture_output=True, text=True, cwd=project, timeout=120,
    )
    last = [l for l in proc.stdout.splitlines() if l.strip()]
    if not last:
        return {"error": "the server answered nothing"}
    body = json.loads(last[-1]).get("result", {})
    text = body.get("content", [{}])[0].get("text", "")
    if body.get("isError"):
        return {"error": text}
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return {"error": f"unparseable answer: {text[:200]}"}


def edges_of(answer: dict, relation: str = "") -> list:
    """Every edge of `answer`, or only the ones of `relation`."""
    relations = answer.get("relations") or {}
    if relation:
        return (relations.get(relation) or {}).get("edges") or []
    out = []
    for entry in relations.values():
        out.extend(entry.get("edges") or [])
    return out


def froms(answer: dict, relation: str) -> list:
    """The declaration each edge of `relation` sits in, in answer order."""
    return [e.get("from") for e in edges_of(answer, relation)]


def unindexed_paths(answer: dict, relation: str):
    """The files `relation` could not read, or None when it states no coverage."""
    entry = (answer.get("relations") or {}).get(relation) or {}
    if "unindexed" not in entry:
        return None
    return [u.get("path") for u in entry["unindexed"]]


def references(project: pathlib.Path, path: str, name: str, relation: str = "") -> dict:
    arguments = {"path": path, "name": name}
    if relation:
        arguments["relation"] = relation
    return call(project, "glyph_references", arguments)


def reference_sites(project: pathlib.Path, path: str, name: str):
    """glyph_references, as {(file, the source text the site covers)}.

    Every relation's edges, flattened. The covered text is read out of the
    corpus rather than trusted from the answer, because the span is what a
    workspace rename writes over.
    """
    a = references(project, path, name)
    if "error" in a:
        return a, None
    out = set()
    for edge in edges_of(a):
        text = (project / edge["path"]).read_text()
        starts, at = [], 0
        for line in text.splitlines(keepends=True):
            starts.append(at)
            at += len(line)

        def offset(end, edge=edge, starts=starts):
            p = edge["range"][end]
            return starts[p["line"]] + p["character"]

        out.add((edge["path"], text[offset("start"):offset("end")]))
    return None, out


def sites(a: dict, key: str) -> list:
    return [s.get("declaration") for s in a.get(key, [])]



def impact(project: pathlib.Path, entity: str, change: dict, **rest) -> dict:
    """One glyph_impact call. Returns {'error': str} or the answer."""
    arguments = {"entity": entity, "change": change}
    arguments.update(rest)
    return call(project, "glyph_impact", arguments)


def verdicts_of(answer: dict, relation: str = "") -> dict:
    """The impact list as {(entity, line): verdict}, optionally one relation."""
    out = {}
    for entry in answer.get("impact") or []:
        if relation and entry.get("relation") != relation:
            continue
        out[(entry.get("entity"), entry.get("line"))] = entry.get("verdict")
    return out


def by_entity(answer: dict, relation: str = "") -> dict:
    """The same, keyed by declaration alone, for an answer with one site each."""
    out = {}
    for entry in answer.get("impact") or []:
        if relation and entry.get("relation") != relation:
            continue
        out.setdefault(entry.get("entity"), []).append(entry.get("verdict"))
    return out


VERDICTS = pathlib.Path("verdicts")

#: Every verdict a `glyph_impact` entry may carry. Closed, and each member is a
#: different claim about the boundary between what Glyph knows and what it does
#: not.
VERDICT_SET = ["WILL_FAIL", "ABSORBS", "SAFE", "UNDETERMINED", "NOT_INDEXED"]


def case_missing_identity() -> tuple[bool, str]:
    """A file whose module header disagrees with its path cannot be keyed.

    The site must be named as unkeyable, not silently promoted into `sites`
    (which would claim a proven edge) and not dropped (which would claim there
    is no relation).
    """
    a = ask(CORPUS / "missing-identity", "src/models.glyph", "Status")
    if "error" in a:
        return False, f"refused instead of naming the site: {a['error']}"
    if sites(a, "sites"):
        return False, f"claimed a proven edge for a site it cannot key: {sites(a, 'sites')}"
    if "models::label" not in sites(a, "unkeyed"):
        return False, f"dropped the site entirely; unkeyed={sites(a, 'unkeyed')}"
    return True, "named under unkeyed, absent from sites"


def case_ambiguous_identity() -> tuple[bool, str]:
    """Two modules declare `Status`. The answer must be about one of them.

    Merging both modules' sites under one name would be a manufactured edge:
    `b::lb` matches on b's Status, which is a different type that happens to
    share a spelling.
    """
    a = ask(CORPUS / "ambiguous-identity", "src/a.glyph", "Status")
    if "error" in a:
        return False, f"refused: {a['error']}"
    found = sites(a, "sites") + sites(a, "nested") + sites(a, "unkeyed")
    if "b::lb" in found:
        return False, "merged a same-named type from another module into the answer"
    if "a::la" not in found:
        return False, f"lost the site it should have found: {found}"
    return True, "resolved in the querying file's context; the same-named type stayed out"


def case_unsupported_entity_field() -> tuple[bool, str]:
    """A record field is not an entity this surface models. It must say so."""
    a = ask(CORPUS / "unsupported-entity", "src/m.glyph", "email")
    if "error" not in a:
        return False, f"answered a question it does not model instead of refusing: {a}"
    return True, "refused and named what the module does declare"


def case_unsupported_entity_record() -> tuple[bool, str]:
    """A record has no variants, so the question does not apply to it.

    Was G190. The answer used to be `{"sites": []}`, shaped exactly like a
    tagged union that genuinely has no match sites. An empty list is a claim:
    it says the relation was computed and found nothing, and here it was never
    applicable. The tool refuses now and names what the declaration is.

    Both halves are asserted, because a refusal that fired on everything would
    pass the first half and destroy the surface. `Status` in the same file is a
    union nothing matches on, and it still answers, still with `[]`.
    """
    a = ask(CORPUS / "unsupported-entity", "src/m.glyph", "User")
    if "error" not in a:
        return False, f"answered a record with a site list instead of refusing: {a}"
    if "record" not in a["error"]:
        return False, f"refused without saying what the declaration is: {a['error'][:120]}"
    b = ask(CORPUS / "unsupported-entity", "src/m.glyph", "Status")
    if "error" in b:
        return False, f"refused a union that merely has no match sites: {b['error'][:120]}"
    if b.get("sites") != []:
        return False, f"the corpus union is meant to have no sites: {sites(b, 'sites')}"
    return True, "refuses the record; a union with no sites still answers []"


def case_variants_are_named_or_explicitly_unread() -> tuple[bool, str]:
    """An answer says what the union's variants are, or why it cannot read them.

    Leaving the field out spells "this union has no variants" and "this answer
    did not reach them" the same way, which is the ambiguity the empty site
    list carried. A caller adding a variant needs the current list to see what
    it is changing.

    Each variant carries its payload and the syntax that constructs it (0.1.121)
    rather than only its name, and the payload half is the same pair: null with
    a reason, never an omission. A bare name was a partial answer shaped like a
    complete one, since a caller handed `Paid` writes `Paid("tx_1")`.
    """
    a = ask(CORPUS / "ambiguous-identity", "src/a.glyph", "Status")
    if "error" in a:
        return False, f"refused: {a['error'][:120]}"
    ty = a.get("type") or {}
    variants = ty.get("variants")
    if variants is None:
        if ty.get("variants_unavailable"):
            return False, (
                "could not read the variants of a declaration this project holds: "
                f"{ty['variants_unavailable'][:100]}"
            )
        return False, f"no variant list and no reason for its absence: {ty}"
    if [v.get("name") for v in variants] != ["Open", "Closed"]:
        return False, f"wrong variant set: {variants}"
    for v in variants:
        if v.get("payload") is None and not v.get("payload_absent"):
            return False, f"a payload is null with no reason beside it: {v}"
        if v.get("construct") is None and not v.get("construct_absent"):
            return False, f"a construction syntax is null with no reason beside it: {v}"
    if [v.get("construct") for v in variants] != ["Open", "Closed"]:
        return False, f"the construction syntax is not what writes one: {variants}"
    return True, "names the variants in declaration order, each with payload and construction"


def case_symbol_refuses_an_unkeyable_identity() -> tuple[bool, str]:
    """`glyph_symbol` on an identity this project cannot key must refuse.

    `src/models.glyph` writes `module app/models` and sits at a path the
    project counts as `models`, so one declaration has two spellings and only
    one of them is an address here. `app/models::Status` is the spelling a
    caller reads off a `glyph_variants` unkeyed site, and answering it from the
    other module's declaration would hand back a description of a symbol the
    query never reached.

    Both halves are asserted, because a refusal that fired on everything would
    pass the first and destroy the tool. `models::Status` is the same
    declaration under the identity this project does key, and it still answers.
    """
    root = CORPUS / "missing-identity"
    a = call(root, "glyph_symbol", {"entity": "app/models::Status"})
    if "error" not in a:
        return False, f"described a symbol under an identity it cannot key: {a}"
    if "app/models" not in a["error"]:
        return False, f"refused without naming the identity asked for: {a['error'][:120]}"
    b = call(root, "glyph_symbol", {"entity": "models::Status"})
    if "error" in b:
        return False, f"refused the identity this project does key: {b['error'][:120]}"
    if b.get("kind") != "union" or [v["name"] for v in b.get("variants") or []] != ["Open", "Closed"]:
        return False, f"the keyed identity answered with the wrong shape: {b}"
    if b.get("exhaustive_match") is not True:
        return False, f"a tagged union is not reported as requiring exhaustive match: {b}"
    return True, "refuses the unkeyable spelling; the keyed one still describes the union"


def case_symbol_keys_a_prelude_identity_and_still_refuses_an_unkeyable_one() -> tuple[bool, str]:
    """A prelude declaration keys to the stdlib module that declares it (G231).

    `std/result::Result` is an identity `glyph_symbol` answers: `std/result` is
    the module the resolver registers the export under, the module the emitter
    writes the import from, and the module `import std/result { Result }`
    resolves through. The answer carries the variants with their payloads, and
    `path`/`range` are absent with the reason, since the stdlib has no Glyph
    source to point at.

    Both halves are asserted, the same way the unkeyable-identity case does it.
    A stdlib branch that answered anything asked of it would pass the first half
    and turn `case_symbol_refuses_an_unkeyable_identity` into a rubber stamp, so
    `app/models::Status` is checked here too: it is still a spelling this
    project cannot key, and it must still refuse.
    """
    root = CORPUS / "missing-identity"
    a = call(root, "glyph_symbol", {"entity": "std/result::Result"})
    if "error" in a:
        return False, f"refused the identity the compiler carries: {a['error'][:140]}"
    if a.get("kind") != "union":
        return False, f"the prelude Result is not reported as a union: {a}"
    if a.get("module") != "std/result" or a.get("entity") != "std/result::Result":
        return False, f"answered under a different identity than it was asked: {a}"
    variants = [(v.get("name"), v.get("payload")) for v in a.get("variants") or []]
    if variants != [("Ok", "T"), ("Err", "E")]:
        return False, f"the variants are not the ones the checker counts: {variants}"
    if a.get("generics") != ["T", "E"]:
        return False, f"the declaration's generics are not reported: {a}"
    for key in ("path", "range"):
        if a.get(key) is not None:
            return False, f"claimed a {key} for a declaration with no Glyph source: {a}"
        if not isinstance(a.get(f"{key}_absent"), str):
            return False, f"{key} is absent with no reason beside it: {a}"

    # A stdlib module answers only for what it exports. A name it does not is a
    # refusal that lists the surface, not an empty description.
    b = call(root, "glyph_symbol", {"entity": "std/result::Nope"})
    if "error" not in b:
        return False, f"described a name `std/result` does not export: {b}"

    # The other half: the branch must not have widened what this tool answers.
    c = call(root, "glyph_symbol", {"entity": "app/models::Status"})
    if "error" not in c:
        return False, f"described a symbol under an identity it cannot key: {c}"
    return True, "keys `std/result::Result`; `app/models::Status` still refuses"


def case_symbol_absent_is_never_omission() -> tuple[bool, str]:
    """Every fact in a `glyph_symbol` answer is a pair.

    A key that is null carries a reason, and a key that is answered carries an
    explicit null beside it. Without both, a caller checking for a key cannot
    tell "this surface does not report it" from "this symbol has none", which
    are opposite claims. The record here has no variants and the union has no
    fields, so one call each exercises both directions.
    """
    root = CORPUS / "unsupported-entity"
    for entity in ("m::User", "m::Status"):
        a = call(root, "glyph_symbol", {"entity": entity})
        if "error" in a:
            return False, f"{entity}: refused: {a['error'][:120]}"
        for key, value in a.items():
            if key.endswith("_absent"):
                continue
            if f"{key}_absent" not in a:
                continue
            reason = a[f"{key}_absent"]
            if value is None and not reason:
                return False, f"{entity}: `{key}` is null and `{key}_absent` says nothing"
            if value is not None and reason is not None:
                return False, f"{entity}: `{key}` is answered and `{key}_absent` also speaks"
        if a.get("kind") == "record" and a.get("variants") is not None:
            return False, f"{entity}: a record came back with a variant list"
    return True, "null carries a reason, answered carries an explicit null, both directions"


def case_missing_identity_change() -> tuple[bool, str]:
    """The unkeyable site again, asked as a change rather than as a lookup.

    A decided consequence here is the manufactured answer in its most
    expensive form: the caller edits believing the compiler will stop at the
    site, and the compiler never keyed it to this type at all.
    """
    a = ask(CORPUS / "missing-identity", "src/models.glyph", "Status", proposed="Pending")
    if "error" in a:
        return False, f"refused instead of naming the site: {a['error'][:120]}"
    decided = [
        s.get("declaration")
        for s in a.get("sites", []) + a.get("nested", [])
        if s.get("consequence") in ("WILL_FAIL", "ABSORBS")
    ]
    if decided:
        return False, f"stated a decided consequence for a site it cannot key: {decided}"
    unkeyed = a.get("unkeyed", [])
    if not unkeyed:
        return False, "dropped the unkeyable site from the change answer"
    wrong = [s.get("consequence") for s in unkeyed if s.get("consequence") != "NOT_INDEXED"]
    if wrong:
        return False, f"an unkeyed site carries a consequence other than NOT_INDEXED: {wrong}"
    return True, "the unkeyable site is NOT_INDEXED, never a decided consequence"


def case_malformed_module() -> tuple[bool, str]:
    """A file that does not parse yields no relation, and must not read as one."""
    a = ask(CORPUS / "malformed-module", "src/m.glyph", "Status")
    if "error" not in a:
        return False, f"answered from a file that does not parse: {a}"
    return True, "refused and pointed at the diagnostics"


def case_unresolved_import() -> tuple[bool, str]:
    """A scrutinee whose type never resolved must be reported as unresolved."""
    a = ask(CORPUS / "unresolved-import", "src/m.glyph", "Status")
    if "error" in a:
        return True, f"refused: {a['error'][:60]}"
    states = [s.get("state") for s in a.get("sites", [])]
    if "exhaustive" in states or "has_catch_all" in states:
        return False, f"claimed a decided state for an unresolvable scrutinee: {states}"
    if "scrutinee_unresolved" not in states:
        return False, f"dropped the site instead of naming it unresolved: {states}"
    return True, "named the site scrutinee_unresolved"


def case_unresolved_import_compiles() -> tuple[bool, str]:
    """The compiler must not call a program with an unresolvable import clean.

    Was G189. `glyph check --no-tsc` used to report "no diagnostics" and exit 0
    here, while the impact surface asked about the same file correctly answered
    `scrutinee_unresolved`. One unresolvable name, two surfaces, one saying it
    did not know and one saying everything was fine.

    The project's `package.json` declares no dependency named `nowhere`, so no
    `npm install` could make that import resolve, and the resolver reports E0104
    without needing the TypeScript pass. The distinction this rests on is the
    one that keeps it safe: a declared dependency that is not installed yet is
    still an npm package, and stays unreported.
    """
    proc = subprocess.run(
        [str(BIN), "check", "src", "--no-tsc"],
        capture_output=True, text=True, cwd=CORPUS / "unresolved-import", timeout=180,
    )
    out = proc.stdout + proc.stderr
    if proc.returncode == 0:
        return False, '"no diagnostics" and exit 0 on a program importing a module that does not exist'
    if "nowhere" not in out:
        return False, f"failed without naming the import that cannot resolve: {out[:200]}"
    # `src/pkg.glyph` imports `tinylog`, which the manifest declares and which is
    # not installed. Reporting it would be the false positive this whole
    # distinction exists to avoid, and it is worse than the gap was.
    if "tinylog" in out:
        return False, f"reported a declared dependency that is merely not installed: {out[:200]}"
    return True, "names `nowhere`, leaves the declared-but-uninstalled `tinylog` alone"


def case_import_spelling() -> tuple[bool, str]:
    """Two projects, one symbol, and the consumer's import spelled two ways.

    `render` declares `label`; `policy` calls it. One project's consumer writes
    `import render { label }` and the other writes `import render` and
    `render.label(s)`. The reference set has to be the same either way.

    Was G186. The namespace spelling used to answer with the declaration and
    nothing else, and the calling module was absent from it entirely. That is
    the partial list shaped exactly like a complete one: not "no references",
    which would be wrong but visible, but a one-entry answer that reads like a
    symbol nobody calls.

    The covered text is asserted as well as the file. This relation is what
    workspace rename writes its edits from, so a site reported as the whole
    `render.label` would rewrite the namespace along with the name.

    Which relation the site lands under is asserted by
    `case_call_spelling`, over all three spellings: the qualified call is a
    CALLS site, as the bare one is.
    """
    root = CORPUS / "import-spelling"
    answers = {}
    for spelling in ("named", "qualified"):
        err, found = reference_sites(root / spelling, "src/render.glyph", "label")
        if err:
            return False, f"{spelling}: refused: {err['error'][:120]}"
        answers[spelling] = found

    for spelling, found in answers.items():
        if ("src/policy.glyph", "label") not in found:
            return False, f"{spelling} lost the call in the consumer: {sorted(found)}"
        wide = [t for _, t in found if t != "label"]
        if wide:
            return False, f"{spelling} reported a span wider than the name: {wide}"

    if answers["named"] != answers["qualified"]:
        return False, (
            "the answer depends on how the consumer spelled its import: "
            f"named={sorted(answers['named'])} qualified={sorted(answers['qualified'])}"
        )
    return True, "both spellings name the declaration and the call, at the name"


PATTERN_SPELLING = CORPUS / "pattern-spelling"


def case_pattern_spelling() -> tuple[bool, str]:
    """Every match arm that names a variant is a REFERENCES site, at the name.

    `st` declares `St = | Open | Done({ n: int })`, and each consumer matches it
    under one spelling: `Open` and `Done(d)` under a named import, `st.Done(d)`,
    `q.Done(d)`, `q.St.Done(d)`, `St.Done(d)`, `q . Done ( d )`, the arm nested
    in `Some(...)` and in an object-pattern field, and an arm inside an
    `@example`.

    Was G809. On 0.1.238 only the named spelling was a site, and its range was
    the whole `Done(d)`, which LSP rename then overwrote, binding and all.

    For each variant and each declaration `glyph_variants` lists, the
    REFERENCES edges from that declaration equal the arms naming the variant
    there. Every covered text is the variant's name (or the union's, for the
    `St` segment). The rename impact carries the same (path, range) set as the
    references relation. The nested and example arms, which `glyph_variants`
    does not list, are pinned one by one.
    """
    project = PATTERN_SPELLING
    v = call(project, "glyph_variants", {"path": "src/st.glyph", "name": "St"})
    if "error" in v:
        return False, f"variants refused: {v['error'][:120]}"
    arms: dict = {}
    for site in v.get("sites") or []:
        for arm in site.get("arms") or []:
            key = (site.get("declaration"), arm.get("variant"))
            arms[key] = arms.get(key, 0) + 1
    if len({d for d, _ in arms}) != 6:
        return False, f"expected six listed match sites, got {sorted(arms)}"
    extra = {
        ("nested::maybe", "Done"): (1, None),
        ("nested::field", "Done"): (1, None),
        ("example::make", "Done"): (1, "example"),
        ("example::make", "Open"): (1, "example"),
    }
    for variant in ("Open", "Done"):
        a = references(project, "src/st.glyph", variant, "REFERENCES")
        if "error" in a:
            return False, f"references {variant} refused: {a['error'][:120]}"
        entry = (a.get("relations") or {}).get("REFERENCES") or {}
        if entry.get("not_indexed"):
            return False, f"{variant}: a site went unread: {entry['not_indexed']}"
        edges = edges_of(a, "REFERENCES")
        wide = sorted({covered(project, e) for e in edges} - {variant})
        if wide:
            return False, f"{variant}: a site covers more than the name: {wide}"
        counts: dict = {}
        for e in edges:
            key = (e.get("from"), e.get("context"))
            counts[key] = counts.get(key, 0) + 1
        for (decl, var), n in arms.items():
            if var == variant and counts.get((decl, None), 0) != n:
                return False, (
                    f"{variant}: {decl} has {n} arm(s) naming it and "
                    f"{counts.get((decl, None), 0)} REFERENCES edge(s)"
                )
        for (decl, var), (n, ctx) in extra.items():
            if var == variant and counts.get((decl, ctx), 0) != n:
                return False, f"{variant}: {decl} (context {ctx}) has {counts.get((decl, ctx), 0)} edges, expected {n}"
        i = impact(project, f"st::{variant}", {"kind": "rename"})
        if "error" in i:
            return False, f"impact rename {variant} refused: {i['error'][:120]}"
        refs = {
            (e["path"], json.dumps(e["range"], sort_keys=True))
            for e in edges if e["path"] != "src/st.glyph"
        }
        hits = {
            (e["path"], json.dumps(e["range"], sort_keys=True))
            for e in i.get("impact") or [] if e.get("relation") == "REFERENCES"
        }
        if refs != hits:
            return False, f"{variant}: references and rename impact disagree: {sorted(refs ^ hits)}"
    a = references(project, "src/st.glyph", "St", "REFERENCES")
    if "error" in a:
        return False, f"references St refused: {a['error'][:120]}"
    texts = sorted({covered(project, e) for e in edges_of(a, "REFERENCES")})
    if texts != ["St"]:
        return False, f"St: a site covers more than the name: {texts}"
    arm_lines = sorted(
        (e["path"], e["range"]["start"]["line"]) for e in edges_of(a, "REFERENCES")
        if e["path"] in ("src/nstype.glyph", "src/typehead.glyph")
        and e["range"]["start"]["line"] in (6, 7)
    )
    want = [("src/nstype.glyph", 6), ("src/nstype.glyph", 7),
            ("src/typehead.glyph", 6), ("src/typehead.glyph", 7)]
    if arm_lines != want:
        return False, f"St: the union segment of an arm is missing: {arm_lines}"
    return True, "every spelling of an arm is a site at the name, and rename impact agrees"


CALL_SPELLING = CORPUS / "call-spelling"


def case_call_spelling() -> tuple[bool, str]:
    """A call is one site whichever way its import is spelled.

    `main::go` writes `fmt(1)` under `import ui { fmt }`, `ui.fmt(1)` under
    `import ui` and `u.fmt(1)` under `import ui as u`. All three apply
    `ui::fmt` to one argument, and the checker treats them alike: adding a
    parameter is E0213 at each, retyping it is E0211. Until 0.1.126 the two
    qualified spellings were filed under REFERENCES, so `glyph_impact` answered
    them NOT_INDEXED with "this site reads the name rather than applying it",
    a verdict that depended on spelling and a reason that was false.

    Asserted on the three surfaces that read the relation: references (the
    relation and the covered text), dependencies of the caller, and impact
    under both signature edits, where the entry must be identical across
    spellings in relation, verdict, diagnostic, reason and argument detail.
    """
    refs, deps, impacts = {}, {}, {}
    for spelling in ELEMENT_SPELLINGS:
        project = CALL_SPELLING / spelling
        a = references(project, "src/ui.glyph", "fmt")
        if "error" in a:
            return False, f"{spelling}: references refused: {a['error'][:120]}"
        refs[spelling] = sorted(
            (e.get("relation"), e.get("from"), covered(project, e))
            for e in edges_of(a) if e.get("path") == "src/main.glyph"
            and e.get("from") is not None
        )
        d = call(project, "glyph_dependencies", {"entity": "main::go"})
        if "error" in d:
            return False, f"{spelling}: dependencies refused: {d['error'][:120]}"
        deps[spelling] = sorted(
            (e.get("relation"), e.get("to"), covered(project, e)) for e in edges_of(d)
        )
        impacts[spelling] = {}
        for kind in ("change_arity", "change_signature_type"):
            i = impact(project, "ui::fmt", {"kind": kind})
            if "error" in i:
                return False, f"{spelling}: impact {kind} refused: {i['error'][:120]}"
            impacts[spelling][kind] = [
                {k: e.get(k) for k in ("relation", "entity", "line", "verdict", "diagnostic",
                                       "because", "arguments")}
                for e in i.get("impact") or [] if e.get("entity") == "main::go"
            ]
    if refs["named"] != [("CALLS", "main::go", "fmt")]:
        return False, f"the named spelling's call is not one CALLS edge at the name: {refs['named']}"
    if deps["named"] != [("CALLS", "ui::fmt", "fmt")]:
        return False, f"`main::go` does not depend on `ui::fmt` through CALLS: {deps['named']}"
    want = {"change_arity": ("WILL_FAIL", "E0213"), "change_signature_type": ("WILL_FAIL", "E0211")}
    for kind, (verdict, code) in want.items():
        sites = impacts["named"][kind]
        if [(s["relation"], s["verdict"], s["diagnostic"]) for s in sites] != [("CALLS", verdict, code)]:
            return False, f"the named call under {kind} is not CALLS {verdict} {code}: {sites}"
    for spelling in ELEMENT_SPELLINGS[1:]:
        for name, got in (("references", refs), ("dependencies", deps), ("impact", impacts)):
            if got[spelling] != got["named"]:
                return False, (f"{name} depends on the import spelling: "
                               f"named={got['named']} {spelling}={got[spelling]}")
    return True, ("the call is one CALLS site under all three spellings, in references, "
                  "dependencies and impact, with the same verdict, reason and arguments")


RECORD_DECLARED = CORPUS / "record-declared"

#: (callee, caller, from, to, the verdict both tools must reach) for
#: `record-declared`: a structural record value against a declared record,
#: local, a second name, imported, generic, all-optional, mistyped, a tagged
#: union, a nested imported field, and one with an extra field. A record with
#: no `tag` is refused against a tagged union (G843); one with a `tag` is the
#: pairing neither half reads. An array is refused against a structural record
#: that requires a field no array has (G866); one whose required fields are all
#: array members is the pairing neither half reads.
#: A function is refused against an array and against a record that requires a
#: field no function has, and an array or a record against a function type
#: (G898); a record whose required fields are all function members is unread.
RECORD_CELLS = (
    ("api::tp", "api::cp", "{ label: string }", "P", "WILL_FAIL"),
    ("api::tq", "api::cq", "{ label: string }", "Q", "WILL_FAIL"),
    ("api::tr", "api::cr", "{ label: string }", "Remote", "WILL_FAIL"),
    ("api::tb", "api::cb", "{ value: string }", "Box<string>", "WILL_FAIL"),
    ("api::tw", "api::cw", "{ x: number }", "W", "WILL_FAIL"),
    ("api::tp", "api::cn", "{ label: number }", "P", "WILL_FAIL"),
    ("api::tu", "api::cu", "{ label: string }", "U", "WILL_FAIL"),
    ("api::th", "api::ch", "{ o: Order }", "HO", "WILL_FAIL"),
    ("api::tp", "api::cx", "{ label: string, extra: number }", "P", "WILL_FAIL"),
    ("api::tu", "api::cv", "{ tag: string }", "U", "UNDETERMINED"),
    ("api::ts", "api::ca", "Array<string>", "{ name: string, n: number }", "WILL_FAIL"),
    ("api::tl", "api::cl", "Array<string>", "{ length: number }", "UNDETERMINED"),
    ("api::ta", "api::fa", "fn() -> number", "Array<string>", "WILL_FAIL"),
    ("api::ts", "api::fs", "fn() -> number", "{ name: string, n: number }", "WILL_FAIL"),
    ("api::tl", "api::fl", "fn() -> number", "{ length: number }", "UNDETERMINED"),
    ("api::tf", "api::af", "Array<string>", "fn() -> number", "WILL_FAIL"),
    ("api::tf", "api::rf", "{ label: string }", "fn() -> number", "WILL_FAIL"),
)


def case_record_against_declared_record() -> tuple[bool, str]:
    """A structural record against a declared record: impact and assignable
    agree on every pairing, in both directions.

    The impact cell asks the relation, and the relation's accepting face is
    the comparison its refusing arm makes, field by field through the whole
    relation with TypeScript's weak-type rule. So an accepted pairing is
    COMPATIBLE in `glyph_assignable` and WILL_FAIL in `glyph_impact`, a
    refused one WILL_FAIL in both, and a pairing neither half reads
    UNDETERMINED in both, each asserted against the tools' own answers rather
    than a fixed table. Until 0.1.127 the cell said "the checker has no rule"
    about a record against a declared record, which was false: the checker
    refused `{ label: number }` against `P` with E0211.

    An accepted pairing's `because` says it reports the checker's own
    comparison, and names the one place it parts from `tsc` when the value
    has a field the declaration does not: an excess property on a fresh
    literal (TS2353).
    """
    seen = set()
    for entity, caller, src, dst, want in RECORD_CELLS:
        a = impact(RECORD_DECLARED, entity, {"kind": "change_signature_type"})
        if "error" in a:
            return False, f"impact on {entity} refused: {a['error'][:120]}"
        entries = [e for e in a.get("impact") or []
                   if e.get("entity") == caller and e.get("relation") == "CALLS"]
        if len(entries) != 1:
            return False, f"no one CALLS site of {entity} in {caller}: {entries}"
        cell = (entries[0].get("arguments") or [{}])[0]
        if cell.get("verdict") != want:
            return False, f"the cell for `{src}` into `{dst}` is {cell.get('verdict')}, not {want}"
        if "has no rule comparing" in (cell.get("because") or ""):
            return False, f"the cell for `{src}` into `{dst}` still says no rule: {cell.get('because')}"
        b = call(RECORD_DECLARED, "glyph_assignable", {"path": "src/api.glyph", "from": src, "to": dst})
        if "error" in b:
            return False, f"assignable `{src}` into `{dst}` refused: {b['error'][:120]}"
        pairing = b.get("verdict")
        seen.add(pairing)
        expect = "WILL_FAIL" if pairing in ("COMPATIBLE", "WILL_FAIL") else pairing
        if cell.get("verdict") != expect:
            return False, (f"impact says {cell.get('verdict')} and assignable says {pairing} "
                           f"about `{src}` into `{dst}`")
        because = b.get("because") or ""
        if pairing == "COMPATIBLE" and "checker's own comparison" not in because:
            return False, f"an accepted pairing does not say whose comparison it is: {because}"
        if pairing == "COMPATIBLE" and ("TS2353" in because) != ("extra" in src):
            return False, f"the width divergence is named on the wrong pairing: {src} -> {because}"
    if seen != {"COMPATIBLE", "WILL_FAIL", "UNDETERMINED"}:
        return False, f"not every direction was exercised: {sorted(seen)}"
    return True, ("seventeen pairings, accepted, refused and unread, each the same answer from "
                  "impact and from assignable")


RECORD_NESTED = CORPUS / "record-nested"


def case_record_cell_held_to_the_edit() -> tuple[bool, str]:
    """A WILL_FAIL on a record argument is a fact about the edit it names.

    `tx(v)` passes a structural record holding an imported `Order` where
    `{ o: Order }` is declared. Since G228 the cell said WILL_FAIL with E0211,
    and under 0.1.125 the edit to `{ o: Other }` drew nothing from Glyph: the
    record arm compared the field through a function that reads no
    declaration, so only `tsc` refused it (TS2345). The verdict was an
    inferred answer standing as a proven one. The field is compared through
    the whole relation now, and this makes the edit in a copy of the corpus
    and reads E0211 at the call.
    """
    a = impact(RECORD_NESTED, "main::tx", {"kind": "change_signature_type"})
    sites = [(e.get("line"), e.get("verdict"), e.get("diagnostic"))
             for e in a.get("impact") or [] if e.get("relation") == "CALLS"]
    if sites != [(11, "WILL_FAIL", "E0211")]:
        return False, f"the call site is not WILL_FAIL E0211: {sites}"
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "record-nested"
        shutil.copytree(RECORD_NESTED, work)
        main = work / "src" / "main.glyph"
        main.write_text(main.read_text().replace("tx(x: { o: Order, })", "tx(x: { o: Other, })"))
        d = call(work, "glyph_diagnostics", {"path": "src/main.glyph"})
        if "error" in d:
            return False, f"diagnostics refused: {d['error'][:120]}"
        got = [(x.get("code"), x["range"]["start"]["line"]) for x in d.get("diagnostics") or []
               if x.get("severity") == "error"]
    if got != [("E0211", 12)]:
        return False, f"the edit the cell named draws {got}, not E0211 at the call"
    return True, "the WILL_FAIL is E0211 at the call once the edit is made"


ELEMENT_SPELLING = CORPUS / "element-spelling"

#: The three ways a consumer can name a component it renders: `import ui
#: { Button }` then `<Button>`, `import ui` then `<ui.Button>`, and
#: `import ui as u` then `<u.Button>`.
ELEMENT_SPELLINGS = ("named", "namespace", "aliased")


def covered(project: pathlib.Path, edge: dict) -> str:
    """The source text an edge's range covers, read out of the corpus."""
    lines = (project / edge["path"]).read_text().splitlines(keepends=True)
    r = edge["range"]
    start = sum(len(l) for l in lines[: r["start"]["line"]]) + r["start"]["character"]
    end = sum(len(l) for l in lines[: r["end"]["line"]]) + r["end"]["character"]
    return "".join(lines)[start:end]


def element_edges(project: pathlib.Path, answer: dict) -> list:
    """Every edge of `answer` as (relation, path, from, line, covered text)."""
    return sorted((
        (e.get("relation"), e.get("path"), e.get("from"), e["range"]["start"]["line"],
         covered(project, e))
        for e in edges_of(answer)
    ), key=repr)


def case_element_spelling() -> tuple[bool, str]:
    """A component element is the same edge whichever way its import is spelled.

    `main::App` renders `ui::Button` twice, once self-closing and once with a
    closing tag, and the three projects differ only in how `main` imports
    `ui`. Was G244: under `import ui` and `import ui as u` the elements were not
    recorded at all, so `glyph_references` answered with the declaration alone
    and `glyph_dependencies` said `main::App` depends on nothing. Under the
    named import the site was recorded and keyed by the whole element, so the
    range covered `<Button label="go" />` and a rename wrote the new name over
    the attributes.

    The named spelling has one edge the others cannot: the `Button` token in
    `import ui { Button }`, at module level. A namespace import writes no such
    token, so it is set aside by its position and every other edge must match
    exactly, including the closing tag, which a rename has to rewrite too.
    """
    answers = {}
    for spelling in ELEMENT_SPELLINGS:
        project = ELEMENT_SPELLING / spelling
        a = references(project, "src/ui.glyph", "Button")
        if "error" in a:
            return False, f"{spelling}: refused: {a['error'][:120]}"
        answers[spelling] = element_edges(project, a)

    binding = [e for e in answers["named"] if e[2] is None]
    if [(e[1], e[4]) for e in binding] != [("src/main.glyph", "Button")]:
        return False, f"the named import's binding token is not the one extra edge: {binding}"
    answers["named"] = [e for e in answers["named"] if e[2] is not None]

    for spelling, edges in answers.items():
        uses = [e for e in edges if e[2] == "main::App"]
        if len(uses) != 3:
            return False, (
                f"{spelling}: `main::App` names the component in two opening tags and one "
                f"closing tag, and the answer has {len(uses)} of them: {edges}"
            )
        wide = [e[4] for e in edges if e[4] != "Button"]
        if wide:
            return False, f"{spelling} reported a span other than the name: {wide}"

    for spelling in ELEMENT_SPELLINGS[1:]:
        if answers[spelling] != answers["named"]:
            return False, (
                "the answer depends on how the consumer spelled its import: "
                f"named={answers['named']} {spelling}={answers[spelling]}"
            )
    return True, "every spelling names both tags of both elements, at the name"


def case_element_spelling_dependencies_and_impact() -> tuple[bool, str]:
    """The two other surfaces that read the same relation agree too.

    `glyph_dependencies` reads the relation outward from `main::App`, and
    `glyph_impact` reads it inward from `ui::Button`. Both used to answer
    nothing under the namespace spellings: no dependency of the component that
    renders it, and a rename of `ui::Button` with no site to rewrite.

    The two count differently, and each count is asserted. A dependency edge
    is an occurrence with a range, the same edge `glyph_references` reports
    with its ends swapped, so the closing tag is one. An impact entry is a
    site, and one element is one site under every change kind, so the closing
    tag folds into the opening one: two elements are two sites, not three.
    """
    deps, impacts = {}, {}
    for spelling in ELEMENT_SPELLINGS:
        project = ELEMENT_SPELLING / spelling
        a = call(project, "glyph_dependencies", {"entity": "main::App"})
        if "error" in a:
            return False, f"{spelling}: dependencies refused: {a['error'][:120]}"
        deps[spelling] = sorted((
            (e.get("relation"), e.get("to"), e["range"]["start"]["line"], covered(project, e))
            for e in edges_of(a)
        ), key=repr)
        impacts[spelling] = {}
        for kind in ("rename", "remove", "change_arity", "change_signature_type"):
            i = impact(project, "ui::Button", {"kind": kind})
            if "error" in i:
                return False, f"{spelling}: impact {kind} refused: {i['error'][:120]}"
            impacts[spelling][kind] = sorted((
                (e.get("relation"), e.get("entity"), e.get("line"), e.get("verdict"),
                 covered(project, e), e.get("because"))
                for e in i.get("impact") or []
                if e.get("entity") is not None
            ), key=repr)

    want = [("REFERENCES", "ui::Button", line, "Button") for line in (6, 7, 7)]
    for spelling in ELEMENT_SPELLINGS:
        if deps[spelling] != want:
            return False, f"{spelling}: `main::App` depends on {deps[spelling]}, not {want}"
        for kind, sites in impacts[spelling].items():
            if [(s[1], s[2], s[4]) for s in sites] != [("main::App", 6, "Button"),
                                                       ("main::App", 7, "Button")]:
                return False, (
                    f"{spelling}: {kind} on `ui::Button` is not one site per element "
                    f"at the opening tag: {sites}"
                )
        if impacts[spelling] != impacts["named"]:
            return False, (
                "the impact of one edit depends on the import spelling: "
                f"named={impacts['named']} {spelling}={impacts[spelling]}"
            )
    # An element and the named import's binding token are neither of them a
    # function value read in a use context, so under an edit that keeps the
    # name each states its own reason. Since G250 and G251 each is decided:
    # both elements write `label` against an inline props record, so each is
    # WILL_FAIL under a type edit and ABSORBS under an arity edit, and the
    # binding is SAFE under both.
    project = ELEMENT_SPELLING / "named"
    for kind, want in (("change_arity", "ABSORBS"), ("change_signature_type", "WILL_FAIL")):
        for site in impacts["named"][kind]:
            element = site[5] or ""
            if "JSX element" not in element or "function value" in element:
                return False, f"an element site under {kind} gives the wrong reason: {element}"
            if site[3] != want:
                return False, f"an element site under {kind} is {site[3]}, not {want}: {site}"
        i = impact(project, "ui::Button", {"kind": kind})
        binding = [e for e in i.get("impact") or [] if e.get("entity") is None]
        because = [e.get("because") or "" for e in binding]
        if len(binding) != 1 or "`import`" not in because[0] or "function value" in because[0]:
            return False, f"the import binding under {kind} gives the wrong reason: {because}"
        if binding[0].get("verdict") != "SAFE" or binding[0].get("diagnostic") is not None:
            return False, f"the import binding under {kind} is not SAFE: {binding[0]}"
    return True, (
        "dependency edges and per-element impact sites match across all three spellings, "
        "each element is decided, and the import binding is SAFE"
    )


ELEMENT_VERDICTS = CORPUS / "element-verdicts"

#: `main::App`'s elements in `element-verdicts`, by 0-based line: the
#: component each renders, and what it writes.
ELEMENT_LINES = {
    10: "Inline",  # label="go" hint={s}
    11: "Inline",  # {...p}
    12: "Named",   # label="go", against a declared `Props`
    13: "Opt",     # nothing
    14: "Opt",     # a child
    15: "Plain",   # a component with no parameter
    16: "Card",    # a `fn` rendered as a component
}


def case_element_verdicts() -> tuple[bool, str]:
    """Every element is decided the way the checker treats it (G251), under
    every import spelling, and the one way an element can be compared with a
    call is held: it answers as the call written with its props record.

    Under `change_signature_type` an element is one argument, the props record
    it builds, against the component's one parameter, through the cell a call
    argument gets, so `<Inline label="go" hint={s} />` must answer what
    `takes({ label: "go", hint: s })` answers against the same parameter type,
    and `<Named label="go" />` what `takesn({ label: "go" })` answers. That is
    asserted against the call's own answer and not a fixed verdict, so the two
    cannot drift apart. The calls are read under the named spelling, where the
    callee is the name itself. A spread is UNDETERMINED (the checker does not
    ask what a spread supplies), and a parameterless component pairs nothing.

    Under `change_arity` the one edit that keeps a component legal decides the
    element: with the props record removed, an element that passes something
    is ABSORBS and one that passes nothing is SAFE. A parameterless component's
    element waits on a record the change does not name, and a `fn` meets no
    bound, so both are NOT_INDEXED. Every one of these was run against the
    checker by making the edit before it was written here.
    """
    sig_fixed = {10: "WILL_FAIL", 11: "UNDETERMINED", 12: "WILL_FAIL", 13: "WILL_FAIL",
                 14: "WILL_FAIL", 15: "UNDETERMINED", 16: "WILL_FAIL"}
    arity_fixed = {10: "ABSORBS", 11: "ABSORBS", 12: "ABSORBS", 13: "SAFE", 14: "ABSORBS",
                   15: "NOT_INDEXED", 16: "NOT_INDEXED"}
    seen = {}
    for spelling in ELEMENT_SPELLINGS:
        project = ELEMENT_VERDICTS / spelling
        got = {}
        for kind in ("change_signature_type", "change_arity"):
            for name in sorted(set(ELEMENT_LINES.values())):
                a = impact(project, f"ui::{name}", {"kind": kind})
                if "error" in a:
                    return False, f"{spelling}: impact {kind} on {name} refused: {a['error'][:120]}"
                for e in a.get("impact") or []:
                    line = e.get("line")
                    if e.get("entity") == "main::App" and ELEMENT_LINES.get(line) == name:
                        args = [g.get("verdict") for g in e.get("arguments") or []]
                        got[(kind, line)] = (e.get("verdict"), tuple(args))
        missing = [(k, l) for k in ("change_signature_type", "change_arity")
                   for l in ELEMENT_LINES if (k, l) not in got]
        if missing:
            return False, f"{spelling}: no element site at {missing}"
        for line, want in sig_fixed.items():
            if got[("change_signature_type", line)][0] != want:
                return False, (f"{spelling}: the element at line {line} is "
                               f"{got[('change_signature_type', line)]} under a type edit, not {want}")
        for line, want in arity_fixed.items():
            if got[("change_arity", line)][0] != want:
                return False, (f"{spelling}: the element at line {line} is "
                               f"{got[('change_arity', line)]} under an arity edit, not {want}")
        seen[spelling] = got
    for spelling in ELEMENT_SPELLINGS[1:]:
        if seen[spelling] != seen["named"]:
            return False, ("an element's verdict depends on the import spelling: "
                           f"named={seen['named']} {spelling}={seen[spelling]}")

    # The element against the call written with its props record.
    project = ELEMENT_VERDICTS / "named"
    for component, callee, el_line, call_line in (("Inline", "takes", 10, 7),
                                                  ("Named", "takesn", 12, 8)):
        a = impact(project, f"ui::{callee}", {"kind": "change_signature_type"})
        call = [e for e in a.get("impact") or []
                if e.get("relation") == "CALLS" and e.get("line") == call_line]
        if len(call) != 1:
            return False, f"no call site of {callee} at line {call_line}: {a}"
        want = (call[0].get("verdict"),
                tuple(g.get("verdict") for g in call[0].get("arguments") or []))
        if seen["named"][("change_signature_type", el_line)] != want:
            return False, (f"<{component}> answers {seen['named'][('change_signature_type', el_line)]} "
                           f"and the call it lowers to, {callee}(...), answers {want}")

    # The named import's binding, for every entity it names.
    for name in sorted(set(ELEMENT_LINES.values())):
        for kind, want in (("change_arity", "SAFE"), ("change_signature_type", "SAFE"),
                           ("rename", "WILL_FAIL"), ("remove", "WILL_FAIL")):
            a = impact(project, f"ui::{name}", {"kind": kind})
            binding = [e.get("verdict") for e in a.get("impact") or [] if e.get("entity") is None]
            if binding != [want]:
                return False, f"the import binding of {name} under {kind} is {binding}, not [{want}]"
    return True, (
        "seven elements decided identically under three spellings, each element agreeing "
        "with the call it lowers to, and the import binding SAFE under both signature edits"
    )


MEMBER_SPELLING = CORPUS / "member-spelling"

#: Every position in `main.glyph` where the consumer names a declaration of
#: `ui`, as (label, a substring of the line, the name, which occurrence of the
#: name in that line). The line is found by its text, so the three spellings,
#: whose columns differ, are asked about the same position.
MEMBER_POSITIONS = (
    ("type position", "pub fn pick", "Props", 0),
    ("value position", "let _b =", "Button", 0),
    ("a self-closing element", 'label="go"', "Button", 0),
    ("an opening tag", 'label="again"', "Button", 0),
    ("its closing tag", 'label="again"', "Button", 1),
)


def member_position(project: pathlib.Path, line_text: str, name: str, nth: int):
    """The 0-based (line, character) of the `nth` `name` on the line holding
    `line_text`, in `project`'s src/main.glyph."""
    for i, line in enumerate((project / "src" / "main.glyph").read_text().splitlines()):
        if line_text in line:
            at = -1
            for _ in range(nth + 1):
                at = line.find(name, at + 1)
            if at >= 0:
                return i, at
    return None


def case_member_spelling_definition_and_hover() -> tuple[bool, str]:
    """Definition and hover on a name are one answer whichever way it is imported.

    The three projects differ only in how `main` brings in `ui`: `import ui
    { Button, Props }`, `import ui`, `import ui as u`. At each position where
    `main` names `Props` or `Button`, `glyph_definition` must answer the same
    entity, file and range, and `glyph_hover` the same type, under all three.

    Was G249. Under the two namespace spellings the definition of `Button` in
    `ui.Button` and in `<ui.Button>` was `null`, because the answer read only
    the resolution table and the table's entry for that path sits on `ui`. In
    type position it was worse than absent: the entry spans all of `ui.Props`
    and names the namespace import, so the answer was the `import ui` line
    with no entity, an exact-looking location for the wrong thing. Hover on
    the member segment was fixed in 0.1.125 and had no check behind it.

    The named answer is required to be a real one, so three spellings agreeing
    on `null` cannot pass.
    """
    defs, hovers = {}, {}
    for spelling in ELEMENT_SPELLINGS:
        project = MEMBER_SPELLING / spelling
        defs[spelling], hovers[spelling] = [], []
        for label, line_text, name, nth in MEMBER_POSITIONS:
            at = member_position(project, line_text, name, nth)
            if at is None:
                return False, f"{spelling}: the corpus has no {label} naming `{name}`"
            args = {"path": "src/main.glyph", "line": at[0], "character": at[1]}
            d = call(project, "glyph_definition", args)
            if isinstance(d, dict) and "error" in d:
                return False, f"{spelling}: definition at the {label} refused: {d['error'][:120]}"
            if d is not None:
                d = {k: d.get(k) for k in ("entity", "entity_absent", "path", "range")}
            defs[spelling].append((label, d))
            h = call(project, "glyph_hover", args)
            if isinstance(h, dict) and "error" in h:
                return False, f"{spelling}: hover at the {label} refused: {h['error'][:120]}"
            hovers[spelling].append((label, h))

    for (label, d), (_, h), (_, _, name, _) in zip(defs["named"], hovers["named"], MEMBER_POSITIONS):
        want = {"entity": f"ui::{name}", "path": "src/ui.glyph"}
        if not d or {k: d.get(k) for k in want} != want or not d.get("range"):
            return False, f"named: definition at the {label} is not `ui::{name}` in src/ui.glyph: {d}"
        if not isinstance(h, str) or not h:
            return False, f"named: hover at the {label} answered {h!r}"

    for spelling in ELEMENT_SPELLINGS[1:]:
        for (label, want), (_, got) in zip(defs["named"], defs[spelling]):
            if got != want:
                return False, (
                    f"definition at the {label} depends on the import spelling: "
                    f"named={want} {spelling}={got}"
                )
        for (label, want), (_, got) in zip(hovers["named"], hovers[spelling]):
            if got != want:
                return False, (
                    f"hover at the {label} depends on the import spelling: "
                    f"named={want!r} {spelling}={got!r}"
                )
    return True, (
        f"{len(MEMBER_POSITIONS)} positions answer one definition and one hover "
        "under every spelling"
    )


def case_calls_relation() -> tuple[bool, str]:
    """CALLS holds the sites that apply the symbol, and says what it missed.

    `app::bill` writes `charge(1)`. `app::handler` writes `apply(charge)`,
    which passes the function rather than applying it, and only the first stops
    compiling when `charge` gains a parameter. Collapsed into one list the two
    are the same fact, which is how a semantic graph becomes a dependency
    graph.

    The coverage half is asserted per relation rather than once per answer.
    `src/unreadable.glyph` does not parse, so occurrences in it were never
    read, and a CALLS list that quietly dropped it would be a partial list
    shaped exactly like a complete one.
    """
    a = references(CORPUS / "relations", "src/lib.glyph", "charge", "CALLS")
    if "error" in a:
        return False, f"refused: {a['error'][:120]}"
    calls = froms(a, "CALLS")
    if calls != ["app::bill"]:
        return False, f"CALLS is not the applied sites alone: {calls}"
    missed = unindexed_paths(a, "CALLS")
    if missed is None:
        return False, "CALLS states no coverage, so its list cannot be read as complete"
    if missed != ["src/unreadable.glyph"]:
        return False, f"the file the sweep could not read is not named: {missed}"
    claimed = {e.get("provenance") for e in edges_of(a, "CALLS")}
    if claimed != {"PROVED"}:
        return False, f"an edge into a module this project holds is not PROVED: {claimed}"
    return True, "the applied site alone, with the unreadable file named"


def case_references_relation() -> tuple[bool, str]:
    """REFERENCES holds every occurrence that is not an application.

    The declaration's own name, the import binding, and `apply(charge)`. The
    call in `app::bill` belongs to the other relation and must not appear
    twice: the two lists partition the occurrences, so a caller reading one of
    them is reading a fact rather than a subset of a vaguer one.

    Coverage is asserted again rather than trusted from the CALLS case. Two
    relations resolved to different depths and returned under one coverage
    statement is exactly the failure the rule exists to prevent.
    """
    a = references(CORPUS / "relations", "src/lib.glyph", "charge", "REFERENCES")
    if "error" in a:
        return False, f"refused: {a['error'][:120]}"
    named = froms(a, "REFERENCES")
    if "app::handler" not in named:
        return False, f"the symbol passed as an argument is missing: {named}"
    if "app::bill" in named:
        return False, f"the applied site is in both relations: {named}"
    if "lib::charge" not in named:
        return False, f"the declaration itself is missing: {named}"
    missed = unindexed_paths(a, "REFERENCES")
    if missed != ["src/unreadable.glyph"]:
        return False, f"REFERENCES states its coverage differently or not at all: {missed}"
    if edges_of(a, "CALLS"):
        return False, "a relation nobody asked for came back with edges"
    return True, "the non-applied sites alone, with its own coverage statement"


def case_provenance_is_proved_or_asserted() -> tuple[bool, str]:
    """An edge the compiler proved and an edge a `.d.ts` claimed are two facts.

    `lib::charge` is a Glyph declaration this project holds, so the resolver
    checked the far end against something it parsed. `tinylog::log` exists
    because `.types/ambient.d.ts` says it does, and `tsc` is what checks it.
    `nowhere::audit` is neither, and reporting it as asserted would name a
    declaration file that does not exist.

    The third value is what keeps the other two honest. Two values would force
    every unresolvable import into one of them, and `ASSERTED` is the one it
    would land on.
    """
    root = CORPUS / "provenance"
    got = {}
    for name in ("charge", "log", "audit"):
        a = references(root, "src/app.glyph", name)
        if "error" in a:
            return False, f"`{name}` refused: {a['error'][:120]}"
        got[name] = a

    want = {"charge": "PROVED", "log": "ASSERTED", "audit": "UNDETERMINED"}
    for name, expected in want.items():
        actual = got[name].get("provenance")
        if actual != expected:
            return False, f"`{name}` is {actual}, not {expected}"

    detail = got["log"].get("provenance_detail") or ""
    if "ambient.d.ts" not in detail:
        return False, f"an asserted edge does not name what asserts it: {detail[:120]}"

    for name, a in got.items():
        stamped = {e.get("provenance") for e in edges_of(a)}
        if stamped and stamped != {want[name]}:
            return False, f"`{name}` edges disagree with the answer: {stamped}"
    return True, "proved, asserted (naming the `.d.ts`), and neither, kept apart"



BOUNDARY = pathlib.Path("boundary")

#: Every origin a node may carry. Closed, and each member says something
#: different about what the compiler is able to establish about the node.
ORIGIN_SET = ["glyph", "extern", "opaque-ts"]


def origins_in(answer: dict) -> set:
    """Every origin stamped on an edge of `answer`, both ends."""
    out = set()
    for edge in edges_of(answer):
        out.add(edge.get("to_origin"))
        if edge.get("from") is not None:
            out.add(edge.get("from_origin"))
    return out


def case_origin_is_a_node_attribute() -> tuple[bool, str]:
    """Three origins, stamped on the node and kept out of its key.

    `model::Kind` is declared in this project's Glyph source, so the compiler
    parsed the declaration and holds its variant list. `wire::Row` is declared
    here too and its definition is an `extern_ts` escape, so the resolver found
    the declaration and there is no shape behind it. `wirestat::Status` is
    declared by no Glyph module at all and exists because
    `.types/ambient.d.ts` says it does.

    `wire::Row` is why this is not provenance under a second name. Its edges
    come back `PROVED`, and correctly: the resolver read the declaration and
    the far end is a fact rather than a claim. What it is not is a declaration
    anything can see into, and a caller reading `PROVED` alone concludes the
    opposite.

    The key half is asserted across a spelling change. `Row` is asked for from
    the file that declares it and from the file that imports it, and both have
    to come back under `wire::Row`: an identity carrying the origin would give
    one declaration two names, which is the failure 0.1.108 spent a release
    removing for the module half.

    A fourth case keeps the three honest. `nowhere::audit` is declared by
    nothing, and rounding it to the nearest origin would name a declaration
    file that does not exist, so it carries no origin and says what was
    checked.
    """
    root = CORPUS / BOUNDARY
    want = {
        ("src/model.glyph", "Kind"): ("model::Kind", "PROVED", "glyph"),
        ("src/wire.glyph", "Row"): ("wire::Row", "PROVED", "extern"),
        ("src/app.glyph", "Row"): ("wire::Row", "PROVED", "extern"),
        ("src/handler.glyph", "Status"): ("wirestat::Status", "ASSERTED", "opaque-ts"),
    }
    answers = {}
    for (path, name), (entity, provenance, origin) in want.items():
        a = references(root, path, name)
        if "error" in a:
            return False, f"`{name}` from {path} refused: {a['error'][:120]}"
        answers[(path, name)] = a
        if a.get("entity") != entity:
            return False, f"`{name}` from {path} is keyed `{a.get('entity')}`, not `{entity}`"
        if a.get("provenance") != provenance:
            return False, f"`{entity}` is {a.get('provenance')}, not {provenance}"
        if a.get("origin") != origin:
            return False, f"`{entity}` has origin {a.get('origin')!r}, not {origin!r}"

    opaque = answers[("src/handler.glyph", "Status")]
    if "ambient.d.ts" not in (opaque.get("origin_detail") or ""):
        return False, (
            "an `opaque-ts` node does not name the declaration it came from: "
            f"{(opaque.get('origin_detail') or '')[:120]}"
        )
    ext = answers[("src/wire.glyph", "Row")]
    if "extern_ts" not in (ext.get("origin_detail") or ""):
        return False, (
            "an `extern` node does not say what made it one: "
            f"{(ext.get('origin_detail') or '')[:120]}"
        )

    # Both ends of every edge, because an edge lifted out of its reply names two
    # nodes and has to say what each of them is.
    for (path, name), (entity, _, origin) in want.items():
        a = answers[(path, name)]
        for edge in edges_of(a):
            if "from_origin" not in edge or "to_origin" not in edge:
                return False, f"an edge of `{entity}` states an origin for neither end or one: {edge}"
            if edge.get("to_origin") != origin:
                return False, f"an edge of `{entity}` disagrees with the answer: {edge['to_origin']}"
            if edge.get("from") is not None and edge.get("from_origin") not in ORIGIN_SET:
                return False, f"the near end of an edge of `{entity}` has no origin: {edge}"

    absent = references(CORPUS / "provenance", "src/app.glyph", "audit")
    if "error" in absent:
        return False, f"`nowhere::audit` refused: {absent['error'][:120]}"
    if absent.get("origin") is not None:
        return False, (
            "a node nothing in this project declares was rounded to an origin: "
            f"{absent.get('origin')}"
        )
    if not absent.get("origin_absent"):
        return False, "a node with no origin does not say what was checked to establish that"

    # The third surface. An impact answer names a node per entry, and a verdict
    # read without knowing what the node is is the thing this attribute exists
    # to stop.
    i = impact(root, "model::Kind", {"kind": "add_variant", "variant": "Void"})
    if "error" in i:
        return False, f"impact refused: {i['error'][:140]}"
    if i.get("origin") != "glyph":
        return False, f"the impact subject carries origin {i.get('origin')!r}"
    unstamped = [e.get("entity") for e in i.get("impact") or [] if e.get("origin") is None]
    if unstamped:
        return False, f"an impact entry names a node with no origin: {unstamped}"
    return True, "glyph, extern and opaque-ts on the node, one key across both spellings"


def case_opaque_node_gets_no_inside_verdict() -> tuple[bool, str]:
    """A node the compiler cannot read is never given a verdict reading it
    would settle.

    `handler::describe` matches on `wirestat::Status` and names two arms with
    no catch-all. Over a Glyph union that shape is `exhaustive`, and it is
    decidable because the declaration is there to check the arm list against.
    Here the declaration is a `.d.ts` no Glyph pass read, so whether those two
    arms are the whole union is not a question this project can answer, and
    `exhaustive` would be a manufactured fact wearing the shape of a computed
    one. The site is named `scrutinee_unresolved` instead, which is the other
    half: dropping it would say no match site exists.

    The change form is asserted too. A `proposed_variant` against a union with
    no readable variant list has to be refused rather than answered, because
    the consequence per site is a fact about an edit and nobody can say whether
    this edit is one.

    `model::Kind` is the control, and it carries the invariant's other half.
    The same two-arm shape over a declaration the compiler holds is
    `exhaustive`, so this is a rule about what cannot be established rather
    than a surface that decides nothing.
    """
    root = CORPUS / BOUNDARY
    a = ask(root, "src/handler.glyph", "Status")
    if "error" in a:
        return False, f"refused instead of naming the site: {a['error'][:140]}"
    if (a.get("type") or {}).get("origin") != "opaque-ts":
        return False, f"the node is not stamped `opaque-ts`: {a.get('type')}"
    states = [s.get("state") for s in a.get("sites", [])]
    if "exhaustive" in states:
        return False, (
            "a site over a node with no readable declaration was called exhaustive, "
            f"which is a claim about a variant list nothing here read: {states}"
        )
    if states != ["scrutinee_unresolved"]:
        return False, f"the site was dropped rather than named unresolved: {states}"
    counted = ((a.get("summary") or {}).get("states") or {}).get("exhaustive")
    if counted:
        return False, f"the summary counts {counted} exhaustive sites over an unreadable node"

    b = ask(root, "src/handler.glyph", "Status", proposed="Gone")
    if "error" not in b:
        return False, f"stated a consequence for an edit to a union it cannot read: {b}"

    ext = ask(root, "src/wire.glyph", "Row")
    if "error" in ext:
        return False, f"the extern node refused: {ext['error'][:140]}"
    if (ext.get("type") or {}).get("origin") != "extern":
        return False, f"the `extern_ts` node is not stamped `extern`: {ext.get('type')}"
    if any(s.get("state") == "exhaustive" for s in ext.get("sites", [])):
        return False, "a site over an `extern_ts` type was called exhaustive"

    control = ask(root, "src/model.glyph", "Kind")
    if "error" in control:
        return False, f"the control refused: {control['error'][:140]}"
    if (control.get("type") or {}).get("origin") != "glyph":
        return False, f"a declaration in this project's Glyph source is {control.get('type')}"
    if [s.get("state") for s in control.get("sites", [])] != ["exhaustive"]:
        return False, (
            "the control site over a declaration the compiler holds is not decided: "
            f"{[s.get('state') for s in control.get('sites', [])]}"
        )
    return True, "the unreadable node is named, not decided; the readable one still is"


GENERATED = pathlib.Path("generated")


def generated_edges(project: pathlib.Path, path: str, name: str):
    """The GENERATED_FROM entry of one answer, or an error string."""
    a = references(project, path, name, "GENERATED_FROM")
    if "error" in a:
        return None, a["error"]
    entry = (a.get("relations") or {}).get("GENERATED_FROM")
    if entry is None:
        return None, "the answer does not hold the relation it was asked for"
    return entry, None


def case_generated_from_is_answered_from_a_record() -> tuple[bool, str]:
    """R5. A generated declaration names the artifact it came from, and whether
    that artifact still holds the bytes it was generated from.

    Five files, and each one is a different answer rather than a different
    shade of the same one.

    `petstore.glyph` was generated and its spec is untouched, so the artifact
    is named and the comparison comes back `UNCHANGED`. `stale.glyph` was
    generated and its spec was edited afterwards in a way that changes no type,
    which is the staleness nothing on disk could see before: the emitted Glyph
    is identical and the recorded hash is not. `orphan.glyph` was generated
    from a spec that is now gone, and that is neither `UNCHANGED` nor
    `CHANGED`: an artifact nobody read was compared with nothing, and rounding
    it to a difference would state a fact about content this build never saw.
    The edge survives, because the record names the artifact whether or not the
    artifact is there.

    The two remaining files are the absences, and they are different absences.
    `hand.glyph` carries no record and no sign of a generator, so no
    declaration in it was generated and `[]` is exact. `legacy.glyph` carries a
    `glyph gen` header written before records existed: it *was* generated, this
    build cannot say from what, and `[]` there would say the opposite of the
    truth. It is named under the relation's own coverage instead.

    `appended::Note` is the sixth. It sits in a generated file, below the
    generated declarations, and the record does not name it. The record is what
    makes that answerable at all: without a per-entity list, "this file is
    generated" would sweep in a declaration the generator never wrote.
    """
    root = CORPUS / GENERATED
    want = {
        ("src/petstore.glyph", "Order"): ("petstore.yaml", "UNCHANGED"),
        ("src/stale.glyph", "Ticket"): ("stale.yaml", "CHANGED"),
        ("src/orphan.glyph", "Ghost"): ("orphan.yaml", None),
    }
    for (path, name), (source, state) in want.items():
        entry, err = generated_edges(root, path, name)
        if err:
            return False, f"`{name}` refused: {err[:140]}"
        edges = entry["edges"]
        if len(edges) != 1:
            return False, f"`{name}` has {len(edges)} generated-from edges, not one"
        edge = edges[0]
        if edge.get("source") != source:
            return False, f"`{name}` names `{edge.get('source')}`, not `{source}`"
        if edge.get("source_state") != state:
            return False, (
                f"`{name}` reports source state {edge.get('source_state')!r}, not {state!r}"
            )
        if state is None and not edge.get("source_state_absent"):
            return False, (
                "a source nothing could read was left with no state and no reason, so the "
                "answer does not say whether it was compared"
            )
        if state is not None and edge.get("source_hash_now") is None:
            return False, f"`{name}` states a source state and no hash it compared against"
        # A generator's record is a claim. PROVED would say the compiler
        # established that this artifact produced this declaration.
        if edge.get("provenance") != "ASSERTED":
            return False, f"a generation record is reported {edge.get('provenance')}, not ASSERTED"
        if edge.get("to") is not None or not edge.get("to_absent"):
            return False, (
                "the far end of a generated-from edge is keyed as if it were a declaration: "
                f"{edge.get('to')!r}"
            )

    for path, name in [("src/hand.glyph", "Receipt"), ("src/appended.glyph", "Note")]:
        entry, err = generated_edges(root, path, name)
        if err:
            return False, f"`{name}` refused: {err[:140]}"
        if entry["edges"] or entry["unindexed"] or entry["not_indexed"]:
            return False, (
                f"`{name}` was reported generated, or reported as unreachable: "
                f"{json.dumps(entry)[:160]}"
            )

    entry, err = generated_edges(root, "src/legacy.glyph", "Invoice")
    if err:
        return False, f"`Invoice` refused: {err[:140]}"
    if entry["edges"]:
        return False, "a file with no readable record produced an edge anyway"
    if [u.get("path") for u in entry["unindexed"]] != ["src/legacy.glyph"]:
        return False, (
            "a file generated before records existed reads as hand-written, so `[]` there "
            "says no declaration in it was generated"
        )
    if "before records existed" not in (entry["unindexed"][0].get("why") or ""):
        return False, f"the coverage entry does not say why: {entry['unindexed'][0]}"

    # Coverage is per relation. The sweep's unreadable file hides occurrences
    # from CALLS and REFERENCES and hides no generation record from this one.
    a = references(root, "src/petstore.glyph", "Order")
    if "error" in a:
        return False, f"the full answer refused: {a['error'][:140]}"
    if unindexed_paths(a, "GENERATED_FROM"):
        return False, (
            "GENERATED_FROM borrowed the sweep's coverage, reporting a gap where the record "
            f"it reads is one file: {unindexed_paths(a, 'GENERATED_FROM')}"
        )
    return True, "the artifact named, the comparison stated, and the two absences kept apart"


def case_the_generation_record_is_byte_identical() -> tuple[bool, str]:
    """R7. Two runs over one unchanged spec write the same bytes, and they are
    the bytes committed here.

    The record is diffed and committed along with the Glyph it annotates, so a
    serialization that reordered between runs would recreate exactly the churn
    the formatter exists to prevent. The check is the acceptance test as
    written: serialize twice, compare bytes. The third comparison is against
    the file in the corpus, which is what catches a change that is stable
    across two runs of one build and different from what shipped.

    The runs happen in a copy of the project with the same relative layout, and
    the paths are relative, so nothing in the output depends on where the copy
    is.
    """
    src = CORPUS / GENERATED
    committed = (src / "src" / "petstore.glyph").read_text()
    runs = []
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "generated"
        (work / "src").mkdir(parents=True)
        shutil.copy(src / "package.json", work / "package.json")
        shutil.copy(src / "petstore.yaml", work / "petstore.yaml")
        for _ in range(2):
            proc = subprocess.run(
                [str(BIN), "gen", "openapi", "petstore.yaml", "--out", "src"],
                cwd=work, capture_output=True, text=True, timeout=120,
            )
            if proc.returncode != 0:
                return False, f"`glyph gen openapi` failed: {proc.stderr.strip()[:160]}"
            runs.append((work / "src" / "petstore.glyph").read_text())

    if runs[0] != runs[1]:
        return False, "two runs over one unchanged spec wrote different bytes"
    if runs[0] != committed:
        return False, (
            "the committed file is not what this build generates, so the record in the "
            "corpus is a fixture rather than an output"
        )

    lines = [l for l in committed.splitlines() if l.startswith("// @generated-from entity ")]
    if lines != sorted(lines):
        return False, f"the entity lines are not sorted by entity id: {lines}"
    if not any(l.startswith("// glyph-graph ") for l in committed.splitlines()):
        return False, "the record carries no format version, so a later format cannot be told apart"
    return True, "identical across runs and identical to what is committed, entity lines sorted"

def case_field_entity() -> tuple[bool, str]:
    """A record field is addressable, and its impact set states its own limits.

    `model` declares `email` on `User` and again on `Contact`, `app` reads both,
    one function reads `email` off an `extern_ts` value the checker sees nothing
    behind, and one constructs a `User` with a record literal.

    Five things have to hold at once, and four of them are about absence.
    The proven site is keyed to the record that declares it, so the other
    record's read stays out. The opaque site is over a type that never resolved
    to a field set, so it is neither promoted into the proven list (a claimed
    edge the compiler never made) nor dropped (which would say the site does
    not exist). The record literal is a class of site this relation does
    not hold at all, so the answer says so rather than letting a list of member
    accesses read as the whole impact set. And coverage is stated per file, so a
    project file the sweep could not read is named rather than left out of a
    list that would then read as complete.
    """
    root = CORPUS / "field-entity"
    a = references(root, "src/model.glyph", "User.email")
    if "error" in a:
        return False, f"refused a record field: {a['error'][:140]}"
    if a.get("entity") != "model::User.email":
        return False, f"the answer is not about the field that was asked for: {a.get('entity')}"

    proven = [(s.get("declaration"), s.get("access")) for s in a.get("sites", [])]
    if ("app::greet", "read") not in proven:
        return False, f"lost the read of the field it was asked about: {proven}"
    if ("model::User", "declaration") not in proven:
        return False, f"the field's own declaration is not a site: {proven}"
    if any(d == "app::reach" for d, _ in proven):
        return False, f"merged the same-named field on another record: {proven}"
    if any(d == "app::opaque" for d, _ in proven):
        return False, f"claimed a proven edge for a site it could not key: {proven}"

    unkeyed = a.get("unkeyed", [])
    if not any(s.get("declaration") == "app::opaque" for s in unkeyed):
        return False, f"dropped the unkeyable site entirely; unkeyed={unkeyed}"
    claimed = [s for s in unkeyed if s.get("indexed") is not False]
    if claimed:
        return False, f"an unkeyed site does not say it is unkeyed: {claimed}"
    unexplained = [s.get("declaration") for s in unkeyed if not s.get("not_indexed")]
    if unexplained:
        return False, f"an unkeyed site with no reason for it: {unexplained}"

    coverage = a.get("unindexed")
    if coverage is None:
        return False, (
            "the answer states no per-file coverage, so a file the sweep could not "
            "read would be missing from it with nothing said"
        )
    if coverage:
        return False, f"named a file as unreadable that this corpus parses: {coverage}"

    classes = a.get("not_indexed")
    if not classes:
        return False, (
            "the answer states no limits, so a list of member accesses reads as "
            "the whole impact set; the record literal in src/app.glyph is not in it"
        )
    if not any("record literal" in c for c in classes):
        return False, f"the construction class is unstated: {classes}"

    # A bare field name is still not an address, because two records here
    # declare `email` and answering about either would be a pick.
    bare = references(root, "src/model.glyph", "email")
    if "error" not in bare:
        return False, f"answered a bare field name as if it were an address: {bare}"
    return True, (
        "keyed to its own record; the opaque site named, the coverage and the "
        "literal class both stated"
    )


def case_mapped_field_reads() -> tuple[bool, str]:
    """A field read off a value out of `map_err` is keyed to its record (G810).

    `mapped` binds `make(n).map_err(to_e2)?`, `lam` does the same with a lambda,
    and `nobang` opens `make(n).map_err(to_e2)` with a `match`. Each reads
    `a.id`. Before 0.1.241 the value had no type, so all three reads were
    unkeyed; now `map_err` returns `Result<Acc, E2>` and each read is a proven
    site of `Acc.id`. An unkeyed list that still named one of them would say
    the compiler could not decide a read it has decided.
    """
    root = CORPUS / "mapped-field-reads"
    a = references(root, "src/a.glyph", "Acc.id")
    if "error" in a:
        return False, f"refused a record field: {a['error'][:140]}"
    if a.get("entity") != "a::Acc.id":
        return False, f"the answer is not about the field that was asked for: {a.get('entity')}"
    proven = [(s.get("declaration"), s.get("access")) for s in a.get("sites", [])]
    for decl in ("a::plain", "a::mapped", "a::lam", "a::nobang"):
        if (decl, "read") not in proven:
            return False, f"the read in {decl} is not a site of Acc.id: {proven}"
    unkeyed = [s.get("declaration") for s in a.get("unkeyed", [])]
    if unkeyed:
        return False, f"a read the checker typed is still unkeyed: {unkeyed}"
    return True, "the reads after map_err, a lambda and a match are keyed; nothing unkeyed"


def summary_arithmetic(a: dict, buckets_key: str) -> str:
    """Why `a`'s summary is not arithmetic over the list beside it, or "".

    The point of a summary is that two callers reading one answer reach the
    same figures. That only holds if the figures are computed from the very
    objects the answer carries, so every total here is checked back against
    the list rather than against a second expectation.
    """
    s = a.get("summary")
    if s is None:
        return "the answer carries no summary, so the totals are the caller's arithmetic again"
    listed = a.get("sites", [])
    if s.get("sites") != len(listed):
        return f"the site total disagrees with the list it summarises: {s.get('sites')} vs {len(listed)}"
    paths = {x.get("path") for x in listed if x.get("path") is not None}
    if s.get("files") != len(paths):
        return f"the file total disagrees with the sites' own paths: {s.get('files')} vs {len(paths)}"
    buckets = s.get(buckets_key)
    if buckets is None:
        return f"no `{buckets_key}` breakdown in the summary: {s}"
    if sum(buckets.values()) != s["sites"]:
        return f"the breakdown does not partition the total: {buckets} against {s['sites']} sites"
    if s.get("not_counted") is None:
        return (
            "the summary states no exclusions at all, so a total that covers everything "
            "and a total that quietly left something out are spelled the same way"
        )
    # One line for the total, one per bucket that has sites in it, one per
    # exclusion. A caller who prints `lines` and acts on them has to see the
    # caveat there and not only in the object.
    want = 1 + sum(1 for n in buckets.values() if n) + len(s["not_counted"])
    if len(s.get("lines", [])) != want:
        return f"the rendered lines do not carry every count and exclusion: {s.get('lines')}"
    return ""


def case_summary_states_what_it_could_not_count() -> tuple[bool, str]:
    """Was G198. A total says what it could not count, or it is a partial list
    with an authoritative figure in front of it.

    The corpus holds three sites the relation keyed across two files, one site
    it could not key (a file whose module line disagrees with its path,
    declaring a namesake `Kind`), and one file that does not parse. "3 match
    sites across 2 files" is true of the first group and, said on its own, is
    the partial-list-as-complete failure in its most persuasive form: a number
    reads as authoritative in a way a list does not, and nothing in it tells
    the caller that a fourth site and an entire file sit outside it.

    Rounding away is what is being tested, so both directions are asserted.
    The unkeyable site must not be folded into the total, which would claim an
    edge this project never made, and it must not be dropped from the summary
    either, which would let the total read as complete.

    Both forms are checked. `proposed_variant` splits the sites by
    consequence, the lookup form splits them by state, and a summary that
    stated its exclusions in one and not the other would leave a caller
    reading the other one exactly as misinformed.
    """
    root = CORPUS / "summary-totals"
    for label, proposed, key in [
        ("as a change", "Pending", "consequences"),
        ("as a lookup", "", "states"),
    ]:
        a = ask(root, "src/kinds.glyph", "Kind", proposed=proposed)
        if "error" in a:
            return False, f"{label}: refused: {a['error'][:120]}"
        wrong = summary_arithmetic(a, key)
        if wrong:
            return False, f"{label}: {wrong}"

        s = a["summary"]
        excluded = {e.get("what"): e for e in s["not_counted"]}

        # The site this project could not key. In the total it would be a
        # claimed edge; missing from the exclusions it would be a site the
        # caller never learns about.
        unkeyed = a.get("unkeyed", [])
        if len(unkeyed) != 1:
            return False, f"{label}: the corpus is meant to hold one unkeyable site: {unkeyed}"
        if any(site.get("declaration") == "stray::spell" for site in a["sites"]):
            return False, f"{label}: counted a site it could not key as one it did"
        if "unkeyed" not in excluded:
            return False, (
                f"{label}: rounded the unkeyable site away: the total says "
                f"{s['sites']} sites and says nothing about the one under `unkeyed`"
            )
        if excluded["unkeyed"].get("sites") != len(unkeyed):
            return False, f"{label}: the exclusion miscounts it: {excluded['unkeyed']}"

        # The file the sweep never opened. Its site count is unknown, and
        # `null` is the only honest figure for it: zero would be a number this
        # answer does not have.
        unread = a.get("unindexed")
        if unread is None:
            return False, f"{label}: the answer names no file the sweep could not read"
        if [u.get("path") for u in unread] != ["src/unreadable.glyph"]:
            return False, f"{label}: the unreadable file is not named: {unread}"
        if "unindexed" not in excluded:
            return False, (
                f"{label}: the total counts only the files it could read and says so nowhere"
            )
        if excluded["unindexed"].get("sites") is not None:
            return False, (
                f"{label}: put a site count on a file nothing was read from: "
                f"{excluded['unindexed']}"
            )
        if excluded["unindexed"].get("files") != len(unread):
            return False, f"{label}: the exclusion miscounts the files: {excluded['unindexed']}"

    # A summary with nothing to exclude states that too, explicitly. An absent
    # field would spell "nothing was left out" and "exclusions were never
    # worked out" the same way, which is the ambiguity an empty site list used
    # to carry.
    clean = ask(CORPUS / "unsupported-entity", "src/m.glyph", "Status")
    if "error" in clean:
        return False, f"a union with no sites refused: {clean['error'][:120]}"
    if clean.get("summary", {}).get("not_counted") != []:
        return False, (
            "a summary with nothing to exclude omits the field rather than emptying it: "
            f"{clean.get('summary')}"
        )
    return True, "the unkeyable site and the unread file are both stated beside the total"

#: The one closed set of relation names. Every tool that names a relation names
#: it from here, and the spelling is the same in a request, in a reply, and in a
#: coverage statement.
VOCABULARY = ["CALLS", "REFERENCES", "MATCH_SITES", "FIELD_ACCESS", "GENERATED_FROM"]


def case_one_relation_vocabulary() -> tuple[bool, str]:
    """Was G193. One set of relation names, spelled the same way everywhere.

    The tree held two sets that never overlapped. `glyph_references` spelled
    CALLS and REFERENCES on the wire; `glyph_variants` named no relation at
    all, and its site kinds were the positional keys `sites`, `nested` and
    `unkeyed`, so position was the only thing telling them apart. A caller
    could not select a relation, because there was no set to select from, and
    could not read one off a reply either.

    The exact-or-absent half is what this case is for. A relation this answer
    does not hold is refused rather than answered with an empty list, because
    `[]` reads as "no such edges exist". And a site the compiler never keyed
    carries no relation at all, because stamping one on it would claim the edge
    its own list exists to deny.

    GENERATED_FROM was in here as the relation nothing answered, refused on
    those grounds. A surface answers it now, so the assertion flipped: it has
    to be selectable, under the same spelling the reply comes back under, from
    the address form that holds it.
    """
    a = references(CORPUS / "relations", "src/lib.glyph", "charge")
    if "error" in a:
        return False, f"refused a symbol: {a['error'][:120]}"
    named = set((a.get("relations") or {}).keys())
    if not named or not named <= set(VOCABULARY):
        return False, f"a reply names a relation outside the set: {sorted(named)}"
    for key, entry in (a.get("relations") or {}).items():
        for edge in entry.get("edges") or []:
            if edge.get("relation") != key:
                return False, (
                    f"an edge under `{key}` spells its relation "
                    f"`{edge.get('relation')}`, so the name is not one name"
                )

    v = ask(CORPUS / "summary-totals", "src/kinds.glyph", "Kind")
    if "error" in v:
        return False, f"refused a union: {v['error'][:120]}"
    if v.get("relation") != "MATCH_SITES":
        return False, f"the match answer names its relation `{v.get('relation')}`"
    for site in v.get("sites") or []:
        if site.get("relation") != "MATCH_SITES":
            return False, f"a keyed match site names `{site.get('relation')}`"
    for site in v.get("unkeyed") or []:
        if site.get("relation") is not None:
            return False, (
                "a site this project never keyed claims a relation: "
                f"{site.get('relation')}"
            )
        if not site.get("relation_absent"):
            return False, "an unkeyed site does not say why it stands in no relation"

    f = references(CORPUS / "field-entity", "src/model.glyph", "User.email")
    if "error" in f:
        return False, f"refused a field: {f['error'][:120]}"
    if f.get("relation") != "FIELD_ACCESS":
        return False, f"the field answer names its relation `{f.get('relation')}`"

    r = references(CORPUS / "relations", "src/lib.glyph", "charge", "MATCH_SITES")
    if "error" not in r:
        return False, (
            "`MATCH_SITES` came back as an answer rather than a refusal, and another "
            "surface is what answers it; an empty list reads as `no such edges exist`"
        )
    if "MATCH_SITES" not in r["error"]:
        return False, "the refusal for `MATCH_SITES` does not name it"

    # `GENERATED_FROM` used to be here, refused on the grounds that nothing
    # answered it. A surface answers it now, so what is asserted is the
    # opposite: it is selectable by the name the reply comes back under, from
    # the address form that holds it.
    g = references(CORPUS / "relations", "src/lib.glyph", "charge", "GENERATED_FROM")
    if "error" in g:
        return False, f"`GENERATED_FROM` is refused where it is answered: {g['error'][:120]}"
    if "GENERATED_FROM" not in (g.get("relations") or {}):
        return False, "asking for `GENERATED_FROM` returned an answer that does not hold it"

    return True, (
        "one set, spelled the same in request and reply; an unkeyed site names "
        "none, and a relation this answer does not hold is refused"
    )



def case_verdict_will_fail() -> tuple[bool, str]:
    """WILL_FAIL is a proof that the site stops compiling, and nothing weaker.

    Two shapes reach it over one union and both were run against the compiler
    before this was written. `sites::exhaustive` names every variant and has no
    catch-all. `sites::declining` also has an arm the checker read nothing from,
    which used to be answered `UNDETERMINED` on the grounds that an unread arm
    might take the new variant. It cannot: a declined arm is neither counted in
    `covered` nor treated as a catch-all, so E0200 fires for the new variant
    either way. Adding `Dash` to `Cell` reports E0200 at both sites and nothing
    at the third, which is what this asserts.
    """
    a = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "add_variant", "variant": "Dash"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    seen = by_entity(a, "MATCH_SITES")
    for decl in ["sites::exhaustive", "sites::declining"]:
        if seen.get(decl) != ["WILL_FAIL"]:
            return False, (
                f"`{decl}` names every variant with no catch-all and the compiler "
                f"reports E0200 there; this answer says {seen.get(decl)}"
            )
    entry = next(e for e in a["impact"] if e.get("entity") == "sites::exhaustive")
    if entry.get("diagnostic") != "E0200":
        return False, f"a proved failure names no diagnostic: {entry}"
    return True, "both sites the compiler fails are WILL_FAIL, and each names E0200"


def case_verdict_absorbs() -> tuple[bool, str]:
    """ABSORBS is a proof that the change lands here and nothing reports it.

    `absorbs::absorbing` has a catch-all naming `Text` only, so `Dash` reaches
    `else`. Run against the compiler: adding the variant produces no diagnostic
    in that module at all. The verdict has to be its own, not WILL_FAIL and not
    SAFE, because the site keeps compiling and stops being right.
    """
    a = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "add_variant", "variant": "Dash"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    seen = by_entity(a, "MATCH_SITES")
    if seen.get("absorbs::absorbing") != ["ABSORBS"]:
        return False, (
            "a catch-all site takes the new variant silently and the compiler "
            f"reports nothing there; this answer says {seen.get('absorbs::absorbing')}"
        )
    entry = next(e for e in a["impact"] if e.get("entity") == "absorbs::absorbing")
    if entry.get("diagnostic") is not None:
        return False, f"an absorbed change claims a diagnostic: {entry}"
    if not entry.get("diagnostic_absent"):
        return False, f"a null diagnostic does not say why it is null: {entry}"
    return True, "the catch-all site is ABSORBS, and it claims no diagnostic"


def case_verdict_safe() -> tuple[bool, str]:
    """SAFE is a proof that the site is still right, not a shrug.

    The same catch-all site, under a different change. Removing `Blank` leaves
    `absorbs::absorbing` naming no arm that is gone, and the module keeps
    compiling: run against the compiler, the only error is in `sites`, which
    imports the name. So one site is SAFE and another over the same union is
    WILL_FAIL under the same edit, which is what stops SAFE from being a
    default.
    """
    a = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "remove_variant", "variant": "Blank"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    seen = by_entity(a, "MATCH_SITES")
    if seen.get("absorbs::absorbing") != ["SAFE"]:
        return False, (
            "a site naming no arm the edit removes keeps compiling and keeps "
            f"meaning what it meant; this answer says {seen.get('absorbs::absorbing')}"
        )
    if seen.get("sites::exhaustive") != ["WILL_FAIL"]:
        return False, (
            "a site whose arm names the removed variant stops resolving; this "
            f"answer says {seen.get('sites::exhaustive')}"
        )
    return True, "SAFE and WILL_FAIL land on two sites over one union under one edit"


def case_verdict_undetermined() -> tuple[bool, str]:
    """UNDETERMINED means reached and not decidable, and it has to stay rare.

    `sites::nested` reaches `Inner` through `A`'s payload and has a catch-all
    one level down. The relation records that catch-all with a depth and not
    with the union it belongs to, so it may be the scope a new `Inner` variant
    lands in or a sibling payload, and the answer cannot tell. That is the
    reason, and the case asserts it is the only entry carrying the verdict:
    every other site in the corpus is decidable, and a verdict that spreads is
    read as "probably safe", which is the inversion of what it means.

    It also asserts the entry is not NOT_INDEXED. The two are different claims:
    the relation does hold this site, and looking harder at this site is not
    what would settle it.
    """
    a = impact(CORPUS / VERDICTS, "cells::Inner", {"kind": "add_variant", "variant": "Z"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    undecided = [e for e in a.get("impact") or [] if e.get("verdict") == "UNDETERMINED"]
    if [e.get("entity") for e in undecided] != ["sites::nested"]:
        return False, (
            "UNDETERMINED is not confined to the site that cannot be decided: "
            f"{[e.get('entity') for e in undecided]}"
        )
    entry = undecided[0]
    if entry.get("relation") != "MATCH_SITES":
        return False, f"an undetermined site names no relation: {entry}"
    if not entry.get("because"):
        return False, f"UNDETERMINED states no reason: {entry}"

    # The other half: the same corpus, a change whose sites are all decidable,
    # and none of them may land here for convenience.
    b = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "add_variant", "variant": "Dash"})
    if "error" in b:
        return False, f"refused: {b['error'][:160]}"
    stray = [e.get("entity") for e in b.get("impact") or [] if e.get("verdict") == "UNDETERMINED"]
    if stray:
        return False, f"a decidable site came back UNDETERMINED: {stray}"
    return True, "one site, reached and not decidable, and no decidable site joins it"


def case_verdict_not_indexed() -> tuple[bool, str]:
    """NOT_INDEXED means the question was never askable, which is not a shrug
    about one site.

    One class, run against the compiler. Giving the parameterless component
    `ui::Plain` a parameter gives it a props record, and what that does to
    `<Plain />` turns on which fields the record requires, which the change
    does not name: that element is NOT_INDEXED, with the class named on the
    entry and on the search. A function read as a value is no longer this
    class (G531): it is decided at the slot the checker compared it in, so
    the REFERENCES search must not list the function-value class any more.

    The second half is the boundary from the other side: `change_signature_type`
    used to ship every call site as NOT_INDEXED (G201), and once the checker
    compared a declared type against a primitive the class stopped being one.
    A call pairing a primitive with a primitive is decided, so it must not
    come back under the verdict that means the question was never askable.
    """
    a = impact(ELEMENT_VERDICTS / "named", "ui::Plain", {"kind": "change_arity"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    plain = [e for e in a.get("impact") or [] if e.get("entity") == "main::App"]
    if not plain or any(e.get("verdict") != "NOT_INDEXED" for e in plain):
        return False, f"an element of a parameterless component under change_arity is not NOT_INDEXED: {plain}"
    for entry in a["impact"]:
        if entry.get("verdict") == "NOT_INDEXED" and not entry.get("because"):
            return False, f"NOT_INDEXED names no class: {entry}"
    refs = [s for s in a.get("searches") or [] if s["relation"] == "REFERENCES"]
    if not refs or not refs[0].get("not_indexed"):
        return False, f"the search states no class it cannot answer: {refs}"
    for search in refs:
        if any("function value still fits" in c for c in search["not_indexed"]):
            return False, f"the REFERENCES search still lists the function-value class: {search}"
    w = impact(CORPUS / VERDICTS, "api::width", {"kind": "change_arity"})
    if any(e.get("verdict") == "NOT_INDEXED" and e.get("entity") == "api::sizer" for e in w.get("impact") or []):
        return False, "a function read as a value is NOT_INDEXED again"

    b = impact(CORPUS / VERDICTS, "api::takes_string", {"kind": "change_signature_type"})
    if "error" in b:
        return False, f"refused: {b['error'][:160]}"
    seen = by_entity(b)
    if seen.get("api::calls_it") != ["WILL_FAIL"]:
        return False, (
            "`takes_string(\"x\")` pairs a primitive with a primitive, which the "
            f"checker compares; this answer says {seen.get('api::calls_it')}"
        )
    entry = next(e for e in b["impact"] if e.get("entity") == "api::calls_it")
    if entry.get("diagnostic") != "E0211":
        return False, f"a proved signature failure names no diagnostic: {entry}"
    if any(e.get("verdict") == "NOT_INDEXED" and e.get("relation") == "CALLS"
           for e in b.get("impact") or []):
        return False, "a call site under change_signature_type is a decided class now"
    return True, "a class absent from the model, said as that; a value read is no longer one"


VALUE_SLOTS = pathlib.Path("value-slots")


def error_sites(project: pathlib.Path, skip: tuple[str, int, int] | None = None) -> set:
    """`check --no-tsc --json` errors as {(file, 0-based line, code)}, leaving
    out lines `skip` names as (file, first, last), the edited body."""
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--json"],
                          capture_output=True, text=True, cwd=project, timeout=300)
    out = set()
    for d in json.loads(proc.stdout).get("diagnostics") or []:
        if d.get("severity", "error") != "error":
            continue
        line = d["range"]["start"]["line"] - 1
        if skip and d.get("file") == skip[0] and skip[1] <= line <= skip[2]:
            continue
        out.add((d.get("file"), line, d.get("code")))
    return out


def impact_sites(answer: dict, verdict: str) -> set:
    return {(e["path"].split("/")[-1], e["line"], e.get("diagnostic"))
            for e in answer.get("impact") or [] if e.get("verdict") == verdict}


def edited_copy(project: pathlib.Path, rel: str, old: str, new: str, tmp: str) -> pathlib.Path:
    work = pathlib.Path(tmp) / project.name
    shutil.copytree(project, work)
    f = work / "src" / rel
    text = f.read_text()
    assert old in text, (rel, old)
    f.write_text(text.replace(old, new))
    return work


def case_a_function_value_is_decided_at_its_slot() -> tuple[bool, str]:
    """A function read as a value is decided where the checker compared it
    (G531), under either import spelling, and the edit proves each verdict.

    No `arity`: `api::sizer` is UNDETERMINED with its slot and both outcomes
    named. `arity: 2` is WILL_FAIL E0204, `arity: 0` ABSORBS, and
    `change_signature_type` WILL_FAIL E0204 with the position decided. The
    named and the namespace read in `value-slots` get the same answer. Then
    each edit is made in a copy: the diagnostics land exactly at the
    WILL_FAIL sites, and nowhere at the ABSORBS one.
    """
    v = CORPUS / VERDICTS
    a = impact(v, "api::width", {"kind": "change_arity"})
    sizer = next((e for e in a.get("impact") or [] if e.get("entity") == "api::sizer"), None)
    if not sizer or sizer["verdict"] != "UNDETERMINED":
        return False, f"no arity: {sizer}"
    if (sizer.get("slot") or {}).get("type") != "fn(number) -> number":
        return False, f"the slot is not the one the checker compared: {sizer.get('slot')}"
    if "Adding a parameter" not in sizer["because"] or "removing one" not in sizer["because"]:
        return False, f"`because` does not name both outcomes: {sizer['because']}"
    answers = {}
    for n, want, code in ((2, "WILL_FAIL", "E0204"), (0, "ABSORBS", None)):
        b = impact(v, "api::width", {"kind": "change_arity", "arity": n})
        e = next(e for e in b["impact"] if e.get("entity") == "api::sizer")
        if e["verdict"] != want or e.get("diagnostic") != code:
            return False, f"arity {n}: {e['verdict']} {e.get('diagnostic')}, wanted {want} {code}"
        answers[n] = b
    c = impact(v, "api::width", {"kind": "change_signature_type"})
    e = next(e for e in c["impact"] if e.get("entity") == "api::sizer")
    if e["verdict"] != "WILL_FAIL" or e.get("diagnostic") != "E0204":
        return False, f"change_signature_type: {e['verdict']} {e.get('diagnostic')}"
    if (e.get("parameters") or [{}])[0].get("verdict") != "WILL_FAIL":
        return False, f"the position is not decided: {e.get('parameters')}"
    s = impact(CORPUS / VALUE_SLOTS, "api::width", {"kind": "change_arity", "arity": 2})
    spelled = {e["entity"]: (e["verdict"], e.get("diagnostic"), (e.get("slot") or {}).get("kind"))
               for e in s.get("impact") or [] if e.get("entity") in ("named::held", "spaced::held")}
    if spelled.get("named::held") != ("WILL_FAIL", "E0204", "const_annotation") or \
            spelled.get("named::held") != spelled.get("spaced::held"):
        return False, f"the two import spellings disagree: {spelled}"
    # Record 265: a generic call that writes its type argument infers
    # nothing, so the read is decided at its argument slot.
    for change in ({"kind": "change_arity", "arity": 2}, {"kind": "change_signature_type"}):
        w = impact(CORPUS / VALUE_SLOTS, "api::width", change)
        e = next((e for e in w.get("impact") or [] if e["path"].endswith("generic.glyph") and e["line"] == 36), None)
        if not e or (e["verdict"], e.get("diagnostic"), (e.get("slot") or {}).get("kind")) != ("WILL_FAIL", "E0211", "argument"):
            return False, f"{change}: keep<fn(number) -> number>(width) is not decided at its argument: {e}"
    with tempfile.TemporaryDirectory() as tmp:
        grown = edited_copy(v, "api.glyph", "pub fn width(n: number) -> number {",
                            "pub fn width(n: number, m: number) -> number {", tmp + "/a")
        got = error_sites(grown, ("api.glyph", 3, 5))
        want = impact_sites(answers[2], "WILL_FAIL")
        if got != want:
            return False, f"arity 2: the compiler reports {sorted(got)}, impact said {sorted(want)}"
        shrunk = edited_copy(v, "api.glyph", "pub fn width(n: number) -> number {\n  return n * 2",
                             "pub fn width() -> number {\n  return 2", tmp + "/b")
        got = error_sites(shrunk, ("api.glyph", 3, 5))
        absorbed = {(f, l) for f, l, _ in impact_sites(answers[0], "ABSORBS")}
        if {(f, l) for f, l, _ in got} & absorbed:
            return False, f"arity 0: a diagnostic landed at an ABSORBS site: {sorted(got)}"
        if got != impact_sites(answers[0], "WILL_FAIL"):
            return False, f"arity 0: the compiler reports {sorted(got)}, impact said {sorted(impact_sites(answers[0], 'WILL_FAIL'))}"
        spaced = edited_copy(CORPUS / VALUE_SLOTS, "api.glyph", "pub fn width(n: number) -> number {",
                             "pub fn width(n: number, m: number) -> number {", tmp + "/c")
        got = error_sites(spaced, ("api.glyph", 3, 5))
        want = impact_sites(s, "WILL_FAIL")
        if not want <= got:
            return False, f"value-slots arity 2: impact's WILL_FAIL {sorted(want)} not all reported: {sorted(got)}"
    return True, "UNDETERMINED with both outcomes, WILL_FAIL E0204 at 2, ABSORBS at 0, both spellings, a written type argument decided, edits agree"


def case_an_uncompared_slot_is_undecided_and_named() -> tuple[bool, str]:
    """A slot the checker did not compare is undecided and says why (G531).

    `let e = width`, `Some(width)` (G763), `let u: unknown = width`,
    `xs.map(width)` (G764), `pub const k = width`, and an argument to a
    generic parameter (`keep`, `pick`, `twice`, `gapply`, record 264) are each UNDETERMINED,
    with `slot` null and a non-empty `slot_absent`, under `change_arity` with
    and without `arity` and under `change_signature_type`. None is SAFE and
    none NOT_INDEXED, and `k`'s reason names `api::k`.
    """
    want_lines = {("named.glyph", 11), ("named.glyph", 12), ("named.glyph", 13), ("named.glyph", 14), ("api.glyph", 9)}
    # Record 264: an argument to a generic parameter, whose slot the call
    # infers partly from the value itself (keep, pick, twice, gapply).
    generic_lines = {("generic.glyph", 32), ("generic.glyph", 33), ("generic.glyph", 34), ("generic.glyph", 35)}
    want_lines |= generic_lines
    for change in ({"kind": "change_arity"}, {"kind": "change_arity", "arity": 2},
                   {"kind": "change_signature_type"}):
        a = impact(CORPUS / VALUE_SLOTS, "api::width", change)
        if "error" in a:
            return False, f"{change}: refused: {a['error'][:160]}"
        found = {}
        for e in a.get("impact") or []:
            key = (e["path"].split("/")[-1], e["line"])
            if key in want_lines:
                found[key] = e
        if set(found) != want_lines:
            return False, f"{change}: missing sites {sorted(want_lines - set(found))}"
        for key, e in found.items():
            if e["verdict"] != "UNDETERMINED" or e.get("slot") is not None or not e.get("slot_absent"):
                return False, f"{change}: {key} is {e['verdict']} slot={e.get('slot')} slot_absent={e.get('slot_absent')!r}"
        for key in generic_lines:
            if "inferred at this call" not in found[key]["slot_absent"]:
                return False, f"{change}: {key}'s slot_absent does not name the inference: {found[key]['slot_absent']!r}"
        k = found[("api.glyph", 9)]
        if "api::k" not in k["because"]:
            return False, f"`k`'s reason does not name `api::k`: {k['because']}"
        if "next_query" in a:
            return False, "a next_query was offered for a hop-1 request"
    return True, "nine uncompared slots, four of them generic parameters, each UNDETERMINED with slot null and the reason named"


SIGNATURE = pathlib.Path("signature-type")


def case_signature_type_unparsed_site_is_unindexed() -> tuple[bool, str]:
    """A call the checker cannot see is in `unindexed`, never in a verdict.

    `change_signature_type` decides each call site per argument against the
    checker's own comparison rules, so it is the kind most tempted to answer
    for a site it never typed. `src/broken.glyph` applies `lib::label` and does
    not parse. The answer has to name that file under the CALLS search's
    `unindexed` and carry no entry from it, while the two sites it could read
    each get the verdict the checker's rules give them. Both are WILL_FAIL with
    E0211: the literal caller, and the caller passing `Cell`, an imported
    second name for `string`, which the checker reads through to the
    primitive (G315) and so decides as a primitive against a primitive
    (G548; this case expected UNDETERMINED before that rule existed).
    """
    a = impact(CORPUS / SIGNATURE, "lib::label", {"kind": "change_signature_type"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    calls = next((s for s in a.get("searches") or [] if s.get("relation") == "CALLS"), None)
    if calls is None:
        return False, f"no CALLS search: {a}"
    unread = [u.get("path") for u in calls.get("unindexed") or []]
    if not any(p and p.endswith("broken.glyph") for p in unread):
        return False, f"the file that does not parse is not named under unindexed: {unread}"
    from_broken = [e for e in a.get("impact") or [] if (e.get("path") or "").endswith("broken.glyph")]
    if from_broken:
        return False, f"a site from a file that does not parse carries a verdict: {from_broken}"
    seen = by_entity(a, "CALLS")
    if seen.get("ok::probe") != ["WILL_FAIL"]:
        return False, f"the literal caller is not proved to fail: {seen.get('ok::probe')}"
    if seen.get("imported::probe") != ["WILL_FAIL"]:
        return False, f"the cross-module alias caller is not decided: {seen.get('imported::probe')}"
    for entry in a.get("impact") or []:
        if entry.get("verdict") == "UNDETERMINED" and not entry.get("because"):
            return False, f"UNDETERMINED states no reason: {entry}"
        if entry.get("verdict") == "WILL_FAIL" and entry.get("diagnostic") != "E0211":
            return False, f"a proved failure names no diagnostic: {entry}"
    return True, "the unparsed file is unindexed, and the two read sites are decided"


ASSIGNABLE = pathlib.Path("assignable")


def assignable(project: pathlib.Path, frm: str, to: str) -> dict:
    return call(project, "glyph_assignable",
                {"path": "src/main.glyph", "from": frm, "to": to})


def case_assignable_has_no_rule_and_says_so() -> tuple[bool, str]:
    """A pairing the checker has no rule for is UNDETERMINED, never compatible.

    `glyph_assignable` is the tool most tempted to answer by the absence of a
    refusal: the relation underneath returns a bool, and its `false` covers
    both "a rule accepted this" and "no rule looked". A function returning
    `void` where one returning an `extern_ts` type is declared is where the
    two come apart for function types: the checker does not read the body,
    so `fn(string) -> void` where `fn(string) -> extern_ts("number")` is
    declared draws nothing and is not thereby correct. Since 0.1.302 (G662)
    a `void` return where a `bool` is declared is a decided refusal, and
    since 0.1.303 (G923) so is one where an `Option` is declared, which was
    this case's undecided pairing until then. The undecided pairing has to
    come back UNDETERMINED
    with the missing rule named, while a pairing a rule does read comes back
    decided either way. Since 0.1.185 (G491) the parameters are read, so
    `fn(string) -> bool` where `fn(number) -> bool` is declared is a decided
    refusal, and two identical function types are COMPATIBLE. A record
    whose field is optional against a declaration that requires it was the
    same shape one level down until 0.1.127 gave it a rule, so it is now a
    decided refusal, and a spelling that reaches a module or a function rather
    than a type is refused rather than answered about.
    """
    silent = assignable(CORPUS / ASSIGNABLE, "fn(string) -> void", 'fn(string) -> extern_ts("number")')
    if "error" in silent:
        return False, f"refused: {silent['error'][:160]}"
    if silent.get("verdict") != "UNDETERMINED":
        return False, f"a pairing no rule reads is {silent.get('verdict')}: {silent}"
    because = silent.get("because") or ""
    if "no rule" not in because:
        return False, f"UNDETERMINED does not name the missing rule: {because[:200]}"
    if silent.get("diagnostics") is not None or not silent.get("diagnostics_absent"):
        return False, f"an undecided pairing carries a diagnostic list: {silent}"

    void_ret = assignable(CORPUS / ASSIGNABLE, "fn(string) -> void", "fn(string) -> bool")
    if void_ret.get("verdict") != "WILL_FAIL":
        return False, f"a void return where a bool is declared is {void_ret.get('verdict')}: {void_ret}"
    void_opt = assignable(CORPUS / ASSIGNABLE, "fn(string) -> void", "fn(string) -> Option<bool>")
    if void_opt.get("verdict") != "WILL_FAIL":
        return False, f"a void return where an Option is declared is {void_opt.get('verdict')}: {void_opt}"

    params = assignable(CORPUS / ASSIGNABLE, "fn(string) -> bool", "fn(number) -> bool")
    if params.get("verdict") != "WILL_FAIL":
        return False, f"a parameter the slot passes and the function refuses is {params.get('verdict')}: {params}"
    if [d.get("code") for d in params.get("diagnostics") or []] != ["E0204", "E0211"]:
        return False, f"the parameter refusal names no codes: {params}"
    arity = assignable(CORPUS / ASSIGNABLE, "fn(string, number) -> void", "fn(string) -> void")
    if arity.get("verdict") != "WILL_FAIL":
        return False, f"a function taking more than the slot passes is {arity.get('verdict')}: {arity}"
    same = assignable(CORPUS / ASSIGNABLE, "fn(string) -> string", "fn(string) -> string")
    if same.get("verdict") != "COMPATIBLE":
        return False, f"a function type against itself is {same.get('verdict')}: {same}"
    fewer = assignable(CORPUS / ASSIGNABLE, "fn(string) -> void", "fn(string, number) -> void")
    if fewer.get("verdict") != "COMPATIBLE":
        return False, f"a function taking fewer than the slot passes is {fewer.get('verdict')}: {fewer}"

    # An alias for a primitive in another module is read through to the
    # primitive since second names became transparent (G315), so `number`
    # where `lib::Id` (`type Id = string`) is declared is a decided refusal
    # with the codes the checker draws, not an undecided pairing (G548).
    alias = assignable(CORPUS / ASSIGNABLE, "number", "lib::Id")
    if alias.get("verdict") != "WILL_FAIL":
        return False, f"an imported primitive alias is {alias.get('verdict')}: {alias}"
    alias_codes = [d.get("code") for d in alias.get("diagnostics") or []]
    if alias_codes != ["E0204", "E0211"]:
        return False, f"the imported-alias refusal names no codes: {alias}"

    refused = assignable(CORPUS / ASSIGNABLE, "Nullable<int>", "int")
    if refused.get("verdict") != "WILL_FAIL":
        return False, f"`Nullable<int>` into `int` is {refused.get('verdict')}: {refused}"
    codes = [d.get("code") for d in refused.get("diagnostics") or []]
    if codes != ["E0204", "E0211"]:
        return False, f"a proved refusal names no codes: {refused}"

    accepted = assignable(CORPUS / ASSIGNABLE, "lib::Shape", "lib::Shape")
    if accepted.get("verdict") != "COMPATIBLE":
        return False, f"one declaration against itself is {accepted.get('verdict')}: {accepted}"

    # A type nobody resolved is refused, not answered about.
    unknown = assignable(CORPUS / ASSIGNABLE, "NotAType", "string")
    if "error" not in unknown:
        return False, f"an unresolved spelling was answered: {unknown}"

    # A record field the value may not carry, where the declaration requires
    # one. The relation refuses it since 0.1.127 (G274), as TypeScript does
    # with TS2345, so the answer is a decided refusal with the codes the
    # checker draws. The other direction, a value that always carries the
    # field, is TypeScript's own rule and stays accepted.
    loose = assignable(CORPUS / ASSIGNABLE, "{ id?: string }", "{ id: string }")
    if loose.get("verdict") != "WILL_FAIL":
        return False, f"an optional field into a required one is {loose.get('verdict')}: {loose}"
    loose_codes = [d.get("code") for d in loose.get("diagnostics") or []]
    if loose_codes != ["E0204", "E0211"]:
        return False, f"the optional-field refusal names no codes: {loose}"
    tight = assignable(CORPUS / ASSIGNABLE, "{ id: string }", "{ id?: string }")
    if tight.get("verdict") != "COMPATIBLE":
        return False, f"a required field into an optional one is {tight.get('verdict')}: {tight}"

    # A spelling that reaches something other than a type is refused, not
    # answered. The `module::name` form always refused one; the spelling form
    # answered UNDETERMINED, one of them carrying the checker's not-yet-inferred
    # `?` inside a verdict.
    for spelling in ("lib", "label", "main::label"):
        named = assignable(CORPUS / ASSIGNABLE, spelling, "string")
        if "error" not in named:
            return False, f"`{spelling}` is not a type and was answered: {named}"

    return True, "the undecided pairings are undecided, and the decided ones are decided"


def case_interface_against_primitive_both_tools() -> tuple[bool, str]:
    """A primitive and an interface: impact and assignable give one answer.

    Until 0.1.182 both tools answered UNDETERMINED for a `string` against an
    interface, in both directions, because the relation had no rule there
    (G460, G502). It now compares a primitive with an interface through the
    value's apparent members, read from TypeScript's library, and refuses an
    interface's value where a primitive is declared. So `string` into
    `HasName` and `HasName` into `string` are refusals, `string` into
    `HasLen` is an acceptance (a string has a `length`, and `tsc` agrees),
    and the impact cell at each call site is the same call: WILL_FAIL for a
    pairing the relation reads either way, with E0211 at the refused one.
    """
    project = CORPUS / ASSIGNABLE
    path = {"path": "src/iface.glyph"}
    want = {
        ("string", "HasName"): "WILL_FAIL",
        ("HasName", "string"): "WILL_FAIL",
        ("string", "HasLen"): "COMPATIBLE",
    }
    for (frm, to), verdict in want.items():
        got = call(project, "glyph_assignable", {**path, "from": frm, "to": to})
        if got.get("verdict") != verdict:
            return False, f"assignable `{frm}` into `{to}` is {got.get('verdict')}, not {verdict}: {got}"
    for entity, caller, to, code in (
        ("iface::named", "iface::by_name", "HasName", "E0211"),
        ("iface::sized", "iface::by_len", "HasLen", None),
    ):
        a = impact(project, entity, {"kind": "change_signature_type"})
        if "error" in a:
            return False, f"impact on {entity} refused: {a['error'][:120]}"
        entries = [e for e in a.get("impact") or []
                   if e.get("entity") == caller and e.get("relation") == "CALLS"]
        if len(entries) != 1:
            return False, f"no one CALLS site of {entity} in {caller}: {entries}"
        cell = (entries[0].get("arguments") or [{}])[0]
        pairing = call(project, "glyph_assignable", {**path, "from": "string", "to": to}).get("verdict")
        expect = "WILL_FAIL" if pairing in ("COMPATIBLE", "WILL_FAIL") else pairing
        if cell.get("verdict") != expect:
            return False, (f"impact says {cell.get('verdict')} and assignable says {pairing} "
                           f"about `string` into `{to}`: {cell}")
        if "no rule" in (cell.get("because") or ""):
            return False, f"the cell for `string` into `{to}` still says no rule: {cell}"
        if code is not None and entries[0].get("diagnostic") != code:
            return False, f"the refused site names {entries[0].get('diagnostic')}, not {code}: {entries[0]}"
    return True, "a primitive and an interface get one answer from impact and from assignable"


def case_bigint_is_not_a_number() -> tuple[bool, str]:
    """A `bigint` is its own type (D38, G500), so no tool calls it a `number`.

    The checker held `bigint` as `number` until G500, and `glyph_assignable`
    answered COMPATIBLE for `bigint` against `number`, which `tsc` refuses
    (TS2322). The two primitives are now compared like any two, so the
    pairing is a decided refusal in both directions, and `int`, a `number`
    (D31), is refused where a `bigint` is declared. An interface only a
    `number` satisfies (`toFixed`) is refused for a `bigint`, because the
    relation reads a `bigint`'s own apparent members (record 204): a
    `bigint` has no `toFixed` and no `length`, and it has `toString`.
    """
    for frm, to in (("bigint", "number"), ("number", "bigint"), ("int", "bigint")):
        got = assignable(CORPUS / ASSIGNABLE, frm, to)
        if got.get("verdict") != "WILL_FAIL":
            return False, f"`{frm}` into `{to}` is {got.get('verdict')}: {got}"
        codes = [d.get("code") for d in got.get("diagnostics") or []]
        if codes != ["E0204", "E0211"]:
            return False, f"`{frm}` into `{to}` names no codes: {got}"
    same = assignable(CORPUS / ASSIGNABLE, "bigint", "bigint")
    if same.get("verdict") != "COMPATIBLE":
        return False, f"`bigint` against itself is {same.get('verdict')}: {same}"
    for path, to in (("src/main.glyph", "Fx"), ("src/iface.glyph", "HasLen")):
        got = call(CORPUS / ASSIGNABLE, "glyph_assignable", {"path": path, "from": "bigint", "to": to})
        if got.get("verdict") != "WILL_FAIL":
            return False, f"`bigint` into `{to}` is {got.get('verdict', got)}, not WILL_FAIL"
    # `Shows` asks for a method every value has. Since 0.1.185 a method
    # member is compared in full (G491), so both a `bigint` and a `number`
    # are accepted.
    shows = assignable(CORPUS / ASSIGNABLE, "bigint", "Shows")
    number = assignable(CORPUS / ASSIGNABLE, "number", "Shows")
    if shows.get("verdict") != "COMPATIBLE" or number.get("verdict") != "COMPATIBLE":
        return False, f"`bigint` into `Shows` is {shows.get('verdict', shows)}, and `number` is {number.get('verdict')}"
    return True, "`bigint` and `number` are refused both ways, and a `bigint` meets an interface by its own members"


def case_generic_interface_application_both_tools() -> tuple[bool, str]:
    """A generic interface application: impact and assignable give one answer.

    Until 0.1.188 both tools answered UNDETERMINED for a value against
    `Cmp<number>`, because the relation never read an interface application
    (G461). It now compares a value against the interface's members with
    each type parameter replaced by its argument. So `Ord` (no `cmp`) into
    `Cmp<number>` and `Cmp<string>` into `Cmp<number>` are refusals, and the
    impact cell at each call site is the relation's own answer: WILL_FAIL
    with E0211 at a refused one. A record that carries the substituted
    members is not refused, and stays UNDETERMINED in both tools, since no
    rule of the relation claims an acceptance where an interface is declared.
    """
    project = CORPUS / ASSIGNABLE
    path = {"path": "src/generic_iface.glyph"}
    want = {
        ("Ord", "Cmp<number>"): "WILL_FAIL",
        ("Cmp<string>", "Cmp<number>"): "WILL_FAIL",
        ("Rec", "Cmp<number>"): "UNDETERMINED",
    }
    for (frm, to), verdict in want.items():
        got = call(project, "glyph_assignable", {**path, "from": frm, "to": to})
        if got.get("verdict") != verdict:
            return False, f"assignable `{frm}` into `{to}` is {got.get('verdict')}, not {verdict}: {got}"
    a = impact(project, "generic_iface::want", {"kind": "change_signature_type"})
    if "error" in a:
        return False, f"impact on generic_iface::want refused: {a['error'][:120]}"
    for caller, frm, code in (
        ("generic_iface::by_ord", "Ord", "E0211"),
        ("generic_iface::by_rec", "Rec", None),
    ):
        entries = [e for e in a.get("impact") or []
                   if e.get("entity") == caller and e.get("relation") == "CALLS"]
        if len(entries) != 1:
            return False, f"no one CALLS site of generic_iface::want in {caller}: {entries}"
        cell = (entries[0].get("arguments") or [{}])[0]
        pairing = want[(frm, "Cmp<number>")]
        if cell.get("verdict") != pairing:
            return False, (f"impact says {cell.get('verdict')} and assignable says {pairing} "
                           f"about `{frm}` into `Cmp<number>`: {cell}")
        if "no rule" in (cell.get("because") or ""):
            return False, f"the cell for `{frm}` into `Cmp<number>` still says no rule: {cell}"
        if entries[0].get("diagnostic") != code:
            return False, f"the site in {caller} names {entries[0].get('diagnostic')}, not {code}: {entries[0]}"
    return True, "a generic interface application gets one answer from impact and from assignable"


def case_imported_interface_both_spellings() -> tuple[bool, str]:
    """A sibling's interface: one answer under both import spellings (G541).

    Until 0.1.197 an interface declared in another module had no member set
    across the edge, so every pairing against it was UNDETERMINED in
    `glyph_assignable` and in `glyph_impact`, where the same pairing against
    a local interface was decided. D34 is a property of the declaration, not
    of the module holding it (record 211): `Other` (no `tag`) into `HasTag`
    and `HoldsS` into `Holds<number>` are refusals with the codes the checker
    draws, under the named import and through the namespace alike, and a
    record carrying the member stays UNDETERMINED, as it does against a local
    interface. The impact cell at each call site of `want` is the cell a
    local interface gets, in either spelling: the argument is a record this
    module declares, so a replacement record under another name is E0211
    there, at `by_tagged` as at `by_other`.
    """
    project = CORPUS / ASSIGNABLE
    for path, iface, holds in (
        ("src/iface_import.glyph", "HasTag", "Holds<number>"),
        ("src/iface_ns.glyph", "sibling_iface.HasTag", "sibling_iface.Holds<number>"),
        ("src/iface_ns.glyph", "sibling_iface::HasTag", "sibling_iface.Holds<number>"),
    ):
        want = {
            ("Other", iface): "WILL_FAIL",
            ("HoldsS", holds): "WILL_FAIL",
            ("Tagged", iface): "UNDETERMINED",
        }
        for (frm, to), verdict in want.items():
            got = call(project, "glyph_assignable", {"path": path, "from": frm, "to": to})
            if got.get("verdict") != verdict:
                return False, f"{path}: `{frm}` into `{to}` is {got.get('verdict', got)}, not {verdict}"
            codes = [d.get("code") for d in got.get("diagnostics") or []]
            if verdict == "WILL_FAIL" and codes != ["E0204", "E0211"]:
                return False, f"{path}: `{frm}` into `{to}` names no codes: {got}"
    a = impact(project, "sibling_iface::want", {"kind": "change_signature_type"})
    if "error" in a:
        return False, f"impact on sibling_iface::want refused: {a['error'][:120]}"
    for caller, verdict, code in (
        ("iface_import::by_other", "WILL_FAIL", "E0211"),
        ("iface_ns::by_other", "WILL_FAIL", "E0211"),
        ("iface_import::by_tagged", "WILL_FAIL", "E0211"),
        ("iface_ns::by_tagged", "WILL_FAIL", "E0211"),
    ):
        entries = [e for e in a.get("impact") or []
                   if e.get("entity") == caller and e.get("relation") == "CALLS"]
        if len(entries) != 1:
            return False, f"no one CALLS site of sibling_iface::want in {caller}: {entries}"
        cell = (entries[0].get("arguments") or [{}])[0]
        if cell.get("verdict") != verdict:
            return False, f"the cell in {caller} is {cell.get('verdict')}, not {verdict}: {cell}"
        if "no rule" in (cell.get("because") or ""):
            return False, f"the cell in {caller} still says no rule: {cell}"
        if entries[0].get("diagnostic") != code:
            return False, f"the site in {caller} names {entries[0].get('diagnostic')}, not {code}: {entries[0]}"
    return True, "a sibling's interface gets one answer under both import spellings, from both tools"


def case_second_name_for_an_interface() -> tuple[bool, str]:
    """A second name for an interface is that interface (G649, record 215).

    `type LN = HasTag` was answered by which module declared the interface:
    for a sibling's, `check` accepted `Other` (no `tag`) while `glyph_impact`
    called the site WILL_FAIL and `glyph_assignable` UNDETERMINED, three
    answers for one pairing; for a local one, D49's identity rule refused
    `Tagged`, which carries `tag` and which `tsc` accepts. Now `Other` into
    `LN` and `LL` is a refusal with the checker's codes in every spelling,
    `Tagged` into either is not refused, and the impact cell at `call_ln` is
    WILL_FAIL with E0211, the diagnostic `check` draws there.
    """
    project = CORPUS / ASSIGNABLE
    for path, alias in (
        ("src/iface_alias.glyph", "LN"),
        ("src/iface_alias.glyph", "LL"),
        ("src/iface_alias_ns.glyph", "LN"),
    ):
        refused = call(project, "glyph_assignable", {"path": path, "from": "Other", "to": alias})
        if refused.get("verdict") != "WILL_FAIL":
            return False, f"{path}: `Other` into `{alias}` is {refused.get('verdict', refused)}, not WILL_FAIL"
        if [d.get("code") for d in refused.get("diagnostics") or []] != ["E0204", "E0211"]:
            return False, f"{path}: `Other` into `{alias}` names no codes: {refused}"
        kept = call(project, "glyph_assignable", {"path": path, "from": "Tagged", "to": alias})
        if kept.get("verdict") != "UNDETERMINED":
            return False, f"{path}: `Tagged` into `{alias}` is {kept.get('verdict', kept)}, not UNDETERMINED"
    for entity, caller in (
        ("iface_alias::takes_ln", "iface_alias::call_ln"),
        ("iface_alias::takes_ll", "iface_alias::call_ll"),
        ("iface_alias_ns::takes_ln", "iface_alias_ns::call_ln"),
    ):
        a = impact(project, entity, {"kind": "change_signature_type"})
        if "error" in a:
            return False, f"impact on {entity} refused: {a['error'][:120]}"
        entries = [e for e in a.get("impact") or []
                   if e.get("entity") == caller and e.get("relation") == "CALLS"]
        if len(entries) != 1:
            return False, f"no one CALLS site of {entity} in {caller}: {entries}"
        cell = (entries[0].get("arguments") or [{}])[0]
        if cell.get("verdict") != "WILL_FAIL" or entries[0].get("diagnostic") != "E0211":
            return False, f"the cell in {caller} is {cell.get('verdict')} / {entries[0].get('diagnostic')}: {entries[0]}"
    return True, "a second name for an interface gets the interface's answer from check, assignable and impact"


def case_an_opaque_body_is_undetermined() -> tuple[bool, str]:
    """A name whose body is `extern_ts` or `typeof` is never judged (G490).

    The checker does not read such a body (D29, D32), so a pairing with one on
    either side is `tsc`'s to decide. Until G490 the nominal rule read two
    different names as two declarations and answered WILL_FAIL for
    `extern_ts("\\"read\\"")` into `"read" | "write"`, and for
    `extern_ts("any")` into a record, both of which `tsc` accepts. Both
    directions are UNDETERMINED now, with a reason, and two declarations the
    checker does read are still refused.
    """
    path = {"path": "src/opaque.glyph"}
    for frm, to in (("Raw", "Mode"), ("Mode", "Raw"), ("Any", "Order"), ("Order", "Any"), ("Raw", "Any")):
        got = call(CORPUS / ASSIGNABLE, "glyph_assignable", {**path, "from": frm, "to": to})
        if got.get("verdict") != "UNDETERMINED":
            return False, f"`{frm}` into `{to}` is {got.get('verdict', got)}, not UNDETERMINED"
        if not got.get("because"):
            return False, f"`{frm}` into `{to}` states no reason: {got}"
    kept = call(CORPUS / ASSIGNABLE, "glyph_assignable", {**path, "from": "Order", "to": "Tag"})
    if kept.get("verdict") != "WILL_FAIL":
        return False, f"`Order` into `Tag` is {kept.get('verdict', kept)}, not WILL_FAIL"
    return True, "an `extern_ts` name is undetermined against a literal union, a record and another name"


def case_interface_value_either_spelling() -> tuple[bool, str]:
    """An interface value gets one verdict however its type is spelled (G536).

    `HasV` and `Box<number>` (under `interface Box<X> { v: X }`) are both
    refused where the record `Ord` is declared (D49) and where a
    `Record<string, number>` map is declared (TS2322 under `tsc`). Before
    G536 each spelling was refused in one of the two places and UNDETERMINED
    in the other, so the answer an agent got depended on how the type was
    written. Both are refused where `Option`, `Result` or `Array` is
    declared too (D49, G586), where before only `Box<number>` was.

    A `Record<string, Raw>` with `Raw = extern_ts("any")` is UNDETERMINED in
    both spellings, never WILL_FAIL: `tsc` may read `Raw` as `any`, and
    `Record<string, any>` takes any object type (record 211). So is `Raw`
    itself, in both directions: G490's guard runs before the interface rule.
    """
    project = CORPUS / ASSIGNABLE
    path = {"path": "src/iface_spelling.glyph"}
    refused = (
        "Ord",
        "Record<string, number>",
        "Option<number>",
        "Result<number, string>",
        "Array<number>",
    )
    for frm in ("HasV", "Box<number>"):
        for to in refused:
            got = call(project, "glyph_assignable", {**path, "from": frm, "to": to})
            if got.get("verdict") != "WILL_FAIL":
                return False, f"assignable `{frm}` into `{to}` is {got.get('verdict')}, not WILL_FAIL: {got}"
        for frm_, to in ((frm, "Record<string, Raw>"), (frm, "Raw"), ("Raw", frm)):
            got = call(project, "glyph_assignable", {**path, "from": frm_, "to": to})
            if got.get("verdict") != "UNDETERMINED":
                return False, f"assignable `{frm_}` into `{to}` is {got.get('verdict')}, not UNDETERMINED: {got}"
    return True, (
        "an interface value is refused in both spellings where a record, a map, an Option, "
        "a Result or an Array is declared, and undecided against an opaque name or a map of one"
    )


DEPENDENCIES = pathlib.Path("dependencies")
EXPORTS = pathlib.Path("exports")


def case_dependencies_out_of_an_unreadable_module() -> tuple[bool, str]:
    """An outgoing edge is exact or it carries no claim at all.

    `glyph_dependencies` reads one declaration's own source, so it is the tool
    most exposed to the other end of an edge: the name resolves here and the
    module it names may be anything. `app::run` calls `lib::make`, which the
    compiler parsed, and `broken::helper`, whose module does not parse at all.
    Both edges exist and they are two different facts, so the first is PROVED
    with an origin and the second is UNDETERMINED with none.

    Holding a file under a module path used to be enough for PROVED, which is
    the shape of the failure this file exists to catch: a well-formed answer
    saying the compiler examined a declaration it never read. The name half is
    asserted too, so a module that parses and declares nothing of that name
    stays undecided rather than being proved by its neighbours.

    Asking about a declaration *inside* the unreadable module is a refusal, not
    an empty edge list, for the reason every refusal here is one: no edges
    would read as "this declaration depends on nothing".
    """
    a = call(CORPUS / DEPENDENCIES, "glyph_dependencies", {"entity": "app::run"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    edges = {}
    for entry in (a.get("relations") or {}).values():
        for edge in entry.get("edges") or []:
            edges[edge.get("to")] = edge
    for to, want in (("lib::make", "PROVED"), ("broken::helper", "UNDETERMINED")):
        edge = edges.get(to)
        if edge is None:
            return False, f"no edge into `{to}`: {sorted(edges)}"
        if edge.get("provenance") != want:
            return False, f"`{to}` is {edge.get('provenance')}, not {want}: {edge}"
    unread = edges["broken::helper"]
    if unread.get("to_origin") is not None:
        return False, f"an edge into a file that does not parse carries an origin: {unread}"
    if not unread.get("to_origin_absent"):
        return False, f"the absent origin gives no reason: {unread}"
    # The field edge is the checker's own, so it names the record that declares
    # the field and never the annotation that reached it.
    field = [e for e in edges.values() if e.get("relation") == "FIELD_ACCESS"]
    if [e.get("to") for e in field] != ["lib::Row.id"]:
        return False, f"the field edge names {[e.get('to') for e in field]}"

    inside = call(CORPUS / DEPENDENCIES, "glyph_dependencies", {"entity": "broken::helper"})
    if "error" not in inside:
        return False, f"answered about a declaration in a file that does not parse: {inside}"
    return True, "the unread far end is undetermined and origin-less; the unread root refuses"


def case_exports_are_never_an_empty_list_by_accident() -> tuple[bool, str]:
    """An export surface is the compiler's set, or it is absent with a reason.

    Three questions with three different answers. `lib` parses, so the list is
    every name another module may import and the two private declarations stay
    out; it is checked against `glyph_symbols`' own `pub` flag rather than
    against a fixture, so the two surfaces cannot drift apart. `unparsed` is a
    file the project holds and the compiler could not read, so `exports` is
    null with the reason and the file is named under `unindexed`. `hidden` sits
    under `node_modules`, which the walk does not enter, so it is refused.

    The middle and last cases are the point. Both could return `[]` and read as
    a module that exports nothing, which is a claim about the program rather
    than about what the answer could reach.
    """
    a = call(CORPUS / EXPORTS, "glyph_exports", {"module": "lib"})
    if "error" in a:
        return False, f"`lib` refused: {a['error'][:160]}"
    got = sorted(e.get("name") for e in a.get("exports") or [])
    symbols = call(CORPUS / EXPORTS, "glyph_symbols", {"query": ""})
    if isinstance(symbols, dict) and "error" in symbols:
        return False, f"glyph_symbols refused: {symbols['error'][:120]}"
    want = sorted(
        s.get("name") for s in symbols
        if s.get("module") == "lib" and s.get("pub")
    )
    if got != want:
        return False, f"the export surface is {got} and the `pub` declarations are {want}"
    if not got:
        return False, "the corpus module is meant to export something"
    for entry in a.get("exports") or []:
        if not entry.get("entity", "").startswith("lib::"):
            return False, f"an entry carries no `module::name` identity: {entry}"
        if "signature" not in entry or "signature_absent" not in entry:
            return False, f"an entry states neither a signature nor why it has none: {entry}"

    unread = call(CORPUS / EXPORTS, "glyph_exports", {"module": "unparsed"})
    if "error" in unread:
        return False, f"`unparsed` refused instead of answering: {unread['error'][:160]}"
    if unread.get("exports") is not None:
        return False, f"a module the compiler could not read reports a list: {unread}"
    if not unread.get("exports_absent"):
        return False, f"the absent list gives no reason: {unread}"
    if not unread.get("unindexed"):
        return False, f"the file it could not read is not named: {unread}"

    outside = call(CORPUS / EXPORTS, "glyph_exports", {"module": "hidden"})
    if "error" not in outside:
        return False, f"a module outside the walk was answered: {outside}"
    if "lib" not in outside["error"]:
        return False, f"the refusal names no module the project holds: {outside['error'][:160]}"
    return True, "the compiler's set, absent with a reason, and a refusal, kept apart"


def case_impact_answers_a_second_hop() -> tuple[bool, str]:
    """A request past hop 1 is answered, not refused.

    The carrier is exact at hop 1 and empty at hop 2, because Glyph never
    infers a declaration's type from its body: a change to X can only
    invalidate expressions that name X. So the answer is the hop-1 answer,
    plus the question that would be exact, as a field a program can read
    rather than an error a program has to parse.
    """
    one = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "add_variant", "variant": "Dash"})
    two = impact(
        CORPUS / VERDICTS,
        "cells::Cell",
        {"kind": "add_variant", "variant": "Dash"},
        depth=2,
    )
    if "error" in two:
        return False, f"a hop-2 request was refused rather than answered: {two['error'][:160]}"
    if two.get("impact") != one.get("impact"):
        return False, "the hop-2 answer is not the hop-1 answer"
    nxt = two.get("next_query")
    if not isinstance(nxt, dict) or nxt.get("tool") != "glyph_impact":
        return False, f"no next_query names the question that would be exact: {nxt}"
    if not isinstance(nxt.get("arguments_template"), dict):
        return False, f"next_query names no arguments to fill in: {nxt}"
    if not nxt.get("roots"):
        return False, f"next_query names no root to ask about: {nxt}"
    if two.get("depth_answered") != 1:
        return False, f"the answer does not say which hop it answered: {two}"
    return True, "hop 1 exact, and the next question named as a field"


def case_a_change_is_required_for_a_consequence() -> tuple[bool, str]:
    """No edit named, no verdict. A lookup wearing a new name is the failure
    this argument exists to prevent, so the request refuses rather than
    answering every entry `REFERENCES`.

    The change kinds are closed too: a kind outside the set is an error, and so
    is one the entity cannot carry.
    """
    a = call(CORPUS / VERDICTS, "glyph_impact", {"entity": "cells::Cell"})
    if "error" not in a:
        return False, "an entity with no change was answered rather than refused"
    if "change" not in a["error"]:
        return False, f"the refusal does not name the missing field: {a['error'][:160]}"

    b = impact(CORPUS / VERDICTS, "cells::Cell", {"kind": "reticulate"})
    if "error" not in b:
        return False, "a change kind outside the closed set was answered"

    c = impact(CORPUS / VERDICTS, "api::width", {"kind": "add_variant", "variant": "Dash"})
    if "error" not in c:
        return False, "a variant was added to something that is not a union"
    return True, "a consequence needs an edit, and the kinds are a closed set"


def case_a_site_in_an_example_is_a_site() -> tuple[bool, str]:
    """A declaration whose only caller is another declaration's `@example`.

    0.1.178 answered its removal with an empty list, and an empty list means no
    site breaks. The example gate compiles that call and fails on it, so the
    site is in the answer, in the declaration the annotation sits above, with
    `context` saying it is in a test (G506, D73).
    """
    project = CORPUS / "example-sites"
    a = impact(project, "fixtures::sample", {"kind": "remove"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    entries = [e for e in a.get("impact") or [] if e.get("relation") == "CALLS"]
    if len(entries) != 1:
        return False, f"expected the one example call, got {len(entries)} CALLS entries"
    e = entries[0]
    want = {"entity": "shout::shout", "context": "example", "verdict": "WILL_FAIL",
            "diagnostic": "E0103", "path": "src/shout.glyph", "line": 4}
    for k, v in want.items():
        if e.get(k) != v:
            return False, f"the example site has {k}={e.get(k)!r}, expected {v!r}"
    refs = references(project, "src/fixtures.glyph", "sample", "CALLS")
    edges = edges_of(refs, "CALLS")
    if [(x.get("from"), x.get("context")) for x in edges] != [("shout::shout", "example")]:
        return False, f"glyph_references does not carry the example call: {edges}"
    return True, "the only caller, an @example, is listed with its context"


def case_a_caller_through_a_field_is_absent_and_named() -> tuple[bool, str]:
    """`change_behavior` walks callers along CALLS, elements and value reads.

    A caller that runs the function only through a function-typed record
    field names the field, never the function, so no edge reaches it. It must
    be absent from `impact`, not guessed into it, and every search must name
    that class under `not_indexed`, so the absence reads as a limit of the
    index rather than as no caller (record 196, section 10).
    """
    project = CORPUS / "behavior-field"
    a = impact(project, "text::normalize", {"kind": "change_behavior"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    got = [(e.get("entity"), e.get("hop"), e.get("verdict")) for e in a.get("impact") or []]
    if got != [("text::handler", 1, "UNDETERMINED")]:
        return False, f"expected only the value read in handler, got {got}"
    if "via_field" in json.dumps(a):
        return False, "a caller reached only through a field is in the answer"
    calls = [s for s in a.get("searches") or [] if s.get("id") == "CALLS:text::normalize"]
    if not calls or not any("function-typed record field" in n for n in calls[0].get("not_indexed", [])):
        return False, f"the CALLS search does not name the field class: {calls}"
    if a.get("complete") is not True:
        return False, "an unbounded walk did not say it is complete"
    return True, "the field caller is absent, and the class is named"


OPAQUE = pathlib.Path("opaque-stdlib")


def case_an_opaque_stdlib_type_against_a_primitive() -> tuple[bool, str]:
    """A stdlib type the checker names is an object, refused against a
    primitive, and the tools that ask the relation say so (G563).

    `glyph_assignable` answers WILL_FAIL for `timers.Timer` against `string`
    in both directions. The impact cell for `takes(t)`, a timer against a
    `string` parameter, is WILL_FAIL and agrees with `assignable`, and the
    checker raises E0211 there. A signature search for `fn(string) -> string`
    no longer lists `std/timers::unref`, whose pairings both directions decide.
    """
    out = []
    for frm, to in (("timers.Timer", "string"), ("string", "timers.Timer")):
        a = call(CORPUS / OPAQUE, "glyph_assignable", {"path": "src/main.glyph", "from": frm, "to": to})
        if "error" in a:
            return False, f"assignable {frm} -> {to} refused: {a['error'][:160]}"
        if a.get("verdict") != "WILL_FAIL":
            return False, f"assignable {frm} -> {to} is {a.get('verdict')}: {a.get('because', '')[:200]}"
        out.append(a)
    b = impact(CORPUS / OPAQUE, "main::takes", {"kind": "change_signature_type"})
    if "error" in b:
        return False, f"impact refused: {b['error'][:160]}"
    site = next((e for e in b.get("impact") or [] if e.get("entity") == "main::probe"), None)
    if not site or site["verdict"] != "WILL_FAIL":
        return False, f"the timer argument's cell is not WILL_FAIL: {site}"
    arg = (site.get("arguments") or [{}])[0]
    if arg.get("verdict") != "WILL_FAIL" or "Timer" not in arg.get("type", ""):
        return False, f"the argument cell disagrees with assignable: {arg}"
    sites = error_sites(CORPUS / OPAQUE)
    if not any(f == "main.glyph" and c == "E0211" for f, _, c in sites):
        return False, f"the checker does not refuse the timer argument: {sorted(sites)}"
    s = signatures(CORPUS / OPAQUE, "fn(string) -> string", path="src/main.glyph")
    if any(m["entity"] == "std/timers::unref" for m in s.get("matches") or []):
        return False, "fn(string) -> string still lists std/timers::unref"
    return True, "WILL_FAIL both ways in assignable, the impact cell agrees, E0211 lands, unref is gone"


RECORD_MAP = pathlib.Path("record-map")

#: G775's relation table, each row asked of `glyph_assignable` and of the
#: checker: (value type, declared type, the verdict the relation gives).
#: `main::X` names a declaration; anything else is a type expression.
RECORD_MAP_ROWS = [
    ("{ EUR: int }", "Record<Currency, int>", "WILL_FAIL"),
    ("{ EUR: int, USD: int }", "Record<Currency, int>", "COMPATIBLE"),
    ("{ EUR: int, USD: int, GBP: int }", "Record<Currency, int>", "WILL_FAIL"),
    ("{ EUR: string, USD: int }", "Record<Currency, int>", "WILL_FAIL"),
    ("{ EUR: int, USD?: int }", "Record<Currency, int>", "WILL_FAIL"),
    ("main::Short", "Record<Currency, int>", "WILL_FAIL"),
    ("main::Wide", "Record<Currency, int>", "WILL_FAIL"),
    ("main::Pair", "Record<Code, int>", "COMPATIBLE"),
    ("main::Pair", "Record<cur.Currency, int>", "COMPATIBLE"),
    ("{ EUR: int }", "Record<cur.Currency, int>", "WILL_FAIL"),
    ("{ EUR: int }", "Nullable<Record<Currency, int>>", "WILL_FAIL"),
    ("{ EUR: int, USD: int }", "Nullable<Record<Currency, int>>", "COMPATIBLE"),
    ("{ EUR: { EUR: int }, USD: { EUR: int, USD: int } }", "Record<Currency, Record<Currency, int>>", "WILL_FAIL"),
    ("{ a: int }", "Record<string, int>", "COMPATIBLE"),
    ("{ a: string }", "Record<string, int>", "WILL_FAIL"),
    ("{ x: int }", "Record<int, int>", "UNDETERMINED"),
    ("main::OP", "Record<Currency, int>", "UNDETERMINED"),
    ("{ a: int, b?: int }", "Record<string, int>", "UNDETERMINED"),
    ("{ a: number }", "Record<string, int>", "COMPATIBLE"),
]


def case_record_against_literal_map_both_ways() -> tuple[bool, str]:
    """A record value where a literal-keyed `Record` is declared is decided
    in both directions (G775, D30).

    `{}` is WILL_FAIL with E0204 and E0211 named; the exact member set is
    COMPATIBLE and the rule cites D30. A declared record with a member
    missing is WILL_FAIL, and one with exactly the members is COMPATIBLE,
    so the two spellings of a record get one answer.
    """
    rows = [
        ("{}", "Record<Currency, int>", "WILL_FAIL"),
        ("{ EUR: int, USD: int }", "Record<Currency, int>", "COMPATIBLE"),
        ("main::Short", "Record<Currency, int>", "WILL_FAIL"),
        ("main::Pair", "Record<Currency, int>", "COMPATIBLE"),
    ]
    for frm, to, want in rows:
        a = assignable(CORPUS / RECORD_MAP, frm, to)
        if "error" in a:
            return False, f"assignable {frm} -> {to} refused: {a['error'][:160]}"
        if a.get("verdict") != want:
            return False, f"{frm} -> {to} is {a.get('verdict')}, not {want}: {a.get('because', '')[:200]}"
        if want == "WILL_FAIL":
            codes = {d.get("code") for d in a.get("diagnostics") or []}
            if codes != {"E0204", "E0211"}:
                return False, f"{frm} -> {to} names {sorted(codes)}, not E0204 and E0211"
        if want == "COMPATIBLE" and "D30" not in a.get("because", ""):
            return False, f"{frm} -> {to} accepts without citing D30: {a.get('because', '')[:200]}"
    return True, "{} WILL_FAIL, the member set COMPATIBLE, and a declared record the same both ways"


def case_record_map_assignable_agrees_with_check() -> tuple[bool, str]:
    """`glyph_assignable` and the checker agree on every row of G775's table.

    Each row is asked of `glyph_assignable`, then written as `pub fn
    pN(v: FROM) -> TO { return v }` in a copy of the project and checked
    under `--no-tsc`. COMPATIBLE never stands where `check` refuses, and
    WILL_FAIL never stands where `check` is silent. UNDETERMINED is silent
    in `check`, since the relation refuses nothing there.
    """
    verdicts = []
    for frm, to, want in RECORD_MAP_ROWS:
        a = assignable(CORPUS / RECORD_MAP, frm, to)
        if "error" in a:
            return False, f"assignable {frm} -> {to} refused: {a['error'][:160]}"
        if a.get("verdict") != want:
            return False, f"{frm} -> {to} is {a.get('verdict')}, not {want}: {a.get('because', '')[:200]}"
        verdicts.append(a["verdict"])
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "p"
        shutil.copytree(CORPUS / RECORD_MAP, work)
        main = work / "src" / "main.glyph"
        text = main.read_text()
        first = text.count("\n")
        lines = []
        for i, (frm, to, _) in enumerate(RECORD_MAP_ROWS):
            frm = frm.removeprefix("main::")
            lines.append(f"pub fn p{i}(v: {frm}) -> {to} {{\n  return v\n}}\n")
        main.write_text(text + "\n" + "\n".join(lines))
        sites = error_sites(work)
    refused = {line for f, line, code in sites if f == "main.glyph" and code == "E0204"}
    others = {(f, line, code) for f, line, code in sites if not (f == "main.glyph" and code == "E0204")}
    if others:
        return False, f"the probes drew other errors: {sorted(others)}"
    # Each probe is four lines (the blank separator, the head, the return,
    # the brace); its `return` is the second line of the four.
    for i, verdict in enumerate(verdicts):
        at = first + 1 + 4 * i + 1
        if (at in refused) != (verdict == "WILL_FAIL"):
            frm, to, _ = RECORD_MAP_ROWS[i]
            return False, f"{frm} -> {to}: assignable says {verdict}, check {'refuses' if at in refused else 'is silent'}"
    if len(refused) != verdicts.count("WILL_FAIL"):
        return False, f"check refused {len(refused)} probes, assignable {verdicts.count('WILL_FAIL')}"
    return True, f"{len(verdicts)} rows: every WILL_FAIL is an E0204, every other verdict is silent"


def case_left_to_tsc_map_key_names_why() -> tuple[bool, str]:
    """A record against a map whose key is numeric, refined or opaque stays
    UNDETERMINED, and the answer names the key's kind (G775)."""
    rows = [
        ("Record<int, int>", "a numeric key"),
        ("Record<number, int>", "a numeric key"),
        ("Record<Slug, int>", "a `where`-refined key"),
        ("Record<Opaque, int>", "a key the checker does not read"),
    ]
    for to, kind in rows:
        a = assignable(CORPUS / RECORD_MAP, "{ x: int }", to)
        if "error" in a:
            return False, f"assignable -> {to} refused: {a['error'][:160]}"
        if a.get("verdict") != "UNDETERMINED":
            return False, f"{{ x: int }} -> {to} is {a.get('verdict')}"
        if kind not in a.get("because", ""):
            return False, f"{{ x: int }} -> {to} does not say {kind!r}: {a.get('because', '')[:200]}"
    return True, "numeric, refined and opaque keys are UNDETERMINED and each answer names its kind"


METHODS = pathlib.Path("method-signatures")

#: The queries every method match is compiled for (record 263, section 4).
#: Each is (query, the parameter types to write, the return type to write).
METHOD_QUERIES = [
    ("fn(string) -> string", ["string"], "string"),
    ("fn(number) -> string", ["number"], "string"),
    ("fn(Array<string>, string) -> bool", ["Array<string>", "string"], "bool"),
    ("fn(Mode) -> string", ["Mode"], "string"),
]


def signatures(project: pathlib.Path, query: str, **rest) -> dict:
    arguments = {"type": query, "limit": 500}
    arguments.update(rest)
    return call(project, "glyph_signatures", arguments)


def method_matches(answer: dict) -> list:
    return [m for m in answer.get("matches") or [] if m.get("kind") == "method"]


def full_check(project: pathlib.Path, no_tsc: bool = False) -> subprocess.CompletedProcess:
    cmd = [str(BIN), "check", "src"] + (["--no-tsc"] if no_tsc else [])
    return subprocess.run(cmd, capture_output=True, text=True, cwd=project, timeout=300)


def case_a_method_match_compiles() -> tuple[bool, str]:
    """A method signature search claims is one `tsc` accepts (G561).

    For each query, every EXACT or ASSIGNABLE method match is written as the
    call it names, `fn p(a0: Q1, a1: Q2) -> R { return a0.m(a1) }`, and the
    whole file must pass full `check`, with `tsc`. `tsc` is what makes this
    worth running: the checker's member table is `esnext`, the build's library
    is `es2022`, and a method between the two passes `--no-tsc` and fails
    TS2550. The control proves `tsc` was reached: `toWellFormed`, which the
    search excludes as newer than the target library, passes `--no-tsc` and
    must fail the full check here.
    """
    lines, claimed = [], 0
    for qi, (query, params, ret) in enumerate(METHOD_QUERIES):
        a = signatures(CORPUS / METHODS, query, path="src/main.glyph")
        if "error" in a:
            return False, f"`{query}` refused: {a['error'][:160]}"
        for mi, m in enumerate(method_matches(a)):
            if m["tier"] not in ("EXACT", "ASSIGNABLE"):
                continue
            claimed += 1
            sig = ", ".join(f"a{i}: {t}" for i, t in enumerate(params))
            lines.append(f"pub fn p{qi}_{mi}({sig}) -> {ret} {{\n  return {m['call']}\n}}\n")
    if claimed < 20:
        return False, f"only {claimed} method matches were claimed across the four queries"
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "p"
        shutil.copytree(CORPUS / METHODS, work)
        main = work / "src" / "main.glyph"
        base = main.read_text()
        main.write_text(base + "\n" + "\n".join(lines))
        proc = full_check(work)
        if proc.returncode != 0:
            return False, f"a claimed method match does not compile under full check: {(proc.stdout + proc.stderr)[-600:]}"
        main.write_text(base + "\npub fn control(a0: string) -> string {\n  return a0.toWellFormed()\n}\n")
        if full_check(work, no_tsc=True).returncode != 0:
            return False, "the es2022 control fails --no-tsc, so it no longer isolates tsc"
        if full_check(work).returncode == 0:
            return False, "the es2022 control passed full check, so tsc was not reached"
    return True, f"{claimed} EXACT/ASSIGNABLE method matches compile under tsc; the es2022 control fails"


def case_every_method_is_listed_excluded_or_counted() -> tuple[bool, str]:
    """No built-in method falls out of a signature answer silently (G561).

    The searched methods, the excluded method classes and the not-searched
    method classes add up to the table, no method is named twice, and every
    method entity is `receiver#name`, never `module::name` or `receiver.name`,
    the spelling of a stdlib function under `import std/string`.
    """
    a = signatures(CORPUS / METHODS, "fn(string) -> string", path="src/main.glyph")
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    searched = (a.get("searched") or {}).get("methods")
    if not isinstance(searched, int) or searched <= 0:
        return False, f"`searched.methods` is not a positive count: {a.get('searched')}"
    method_classes = [c for c in (a.get("excluded") or []) + (a.get("not_searched") or [])
                      if "built-in methods" in c.get("class", "")]
    if len(method_classes) != 6:
        return False, f"expected four excluded and two not-searched method classes, got {[c['class'] for c in method_classes]}"
    named = []
    for c in method_classes:
        if c.get("count") != len(c.get("names") or []):
            return False, f"a class's count disagrees with its names: {c['class']}"
        named.extend(c["names"])
    total = searched + len(named)
    rows = (ROOT / "glyph-compiler/crates/glyph-typechecker/src/builtin_methods.rs").read_text()
    table = rows.count("BuiltinMethod { name: ")
    if len(set(named)) != len(named):
        return False, "a method is named in two classes"
    matched = [m["entity"] for m in method_matches(a)]
    if set(matched) & set(named):
        return False, f"a method is both matched and excluded: {set(matched) & set(named)}"
    for e in matched + named:
        if "#" not in e or "::" in e or "." in e.split("#")[0]:
            return False, f"a method entity is not `receiver#name`: {e}"
    if not any(m["entity"] == "string#trim" for m in method_matches(a)):
        return False, "`string#trim` is not a match for fn(string) -> string"
    if not any(m["entity"] == "std/string::trim" for m in a.get("matches") or []):
        return False, "the stdlib twin `std/string::trim` is not listed beside the method"
    if total != table:
        return False, f"searched + excluded + not searched is {total} methods, and the table holds {table}"
    return True, f"{searched} searched + {len(named)} excluded or counted = the table's {table}, each once, each `receiver#name`"


def case_from_optional_publishes_no_signature_and_is_not_searched() -> tuple[bool, str]:
    """`option.from_optional` has no published signature, says why, and is
    counted as not searched (G393a, D102).

    Its parameter is a read that may be absent, which no Glyph type spells.
    `fn<T>(T) -> Option<T>` would claim it takes any `T`, and the checker
    refuses most of them (E0267). So `glyph llms --json` publishes
    `signature` null with a `signature_absent` naming D102, and a signature
    search names it under the stdlib functions it did not compare.
    """
    out = subprocess.run([str(BIN), "llms", "--json"], capture_output=True, text=True)
    doc = json.loads(out.stdout)
    rows = [e for m in doc["stdlib"]["modules"] if m["path"] == "std/option" for e in m["exports"]]
    row = next((e for e in rows if e["name"] == "from_optional"), None)
    if row is None:
        return False, "std/option publishes no from_optional row"
    if row.get("signature") is not None:
        return False, f"from_optional publishes a signature: {row['signature']}"
    absent = row.get("signature_absent") or ""
    if "D102" not in absent or "may be absent" not in absent:
        return False, f"the absent reason does not name the read: {absent[:200]}"
    a = signatures(CORPUS / METHODS, "fn(string) -> Option<string>", path="src/main.glyph")
    if "error" in a:
        return False, f"signatures refused: {a['error'][:160]}"
    if any(m.get("entity") == "std/option::from_optional" for m in a.get("matches") or []):
        return False, "from_optional is a signature match"
    unsigned = next((c for c in a.get("not_searched") or [] if c.get("class") == "stdlib functions with no signature"), None)
    if not unsigned or "std/option::from_optional" not in (unsigned.get("names") or []):
        return False, "from_optional is not named under the stdlib functions with no signature"
    return True, "signature null with a D102 reason, never matched, named as not searched"


LITERAL_KEY = pathlib.Path("literal-key-read")

#: (0-based line, character on the read's last character, what check says).
LITERAL_KEY_READS = [
    (10, 12, "accepted"),  # m[e], e: Engine
    (14, 16, "accepted"),  # m.legacy
    (18, 12, "E0224"),     # m[s], s: string, on a literal key
    (22, 12, "E0224"),     # m[s] on a `string` key
]


def case_a_literal_key_read_hovers_as_its_value() -> tuple[bool, str]:
    """A literal-keyed map read that `check` accepts hovers as `V`, and a
    read E0224 refuses never hovers as `V` (G372, D77).

    The read is typed in one place, the checker, so the hover and the
    verdict cannot disagree unless one of them reads something else.
    """
    sites = error_sites(CORPUS / LITERAL_KEY)
    for line, ch, want in LITERAL_KEY_READS:
        refused = (("main.glyph", line, "E0224") in sites)
        if refused != (want == "E0224"):
            return False, f"line {line + 1}: check {'refuses' if refused else 'accepts'} the read, expected {want}"
        h = call(CORPUS / LITERAL_KEY, "glyph_hover", {"path": "src/main.glyph", "line": line, "character": ch})
        if isinstance(h, dict) and "error" in h:
            return False, f"line {line + 1}: hover refused: {h['error'][:120]}"
        if want == "accepted" and h != "Fee":
            return False, f"line {line + 1}: an accepted read hovers as {h!r}, not `Fee`"
        if want == "E0224" and isinstance(h, str) and "Fee" in h and "Record" not in h:
            return False, f"line {line + 1}: a refused read hovers as {h!r}"
    # A `string` index into a literal key is also outside the key (E0204).
    others = {s for s in sites if s[2] != "E0224" and s != ("main.glyph", 18, "E0204")}
    if others:
        return False, f"the corpus drew other errors: {sorted(others)}"
    return True, "two accepted reads hover `Fee`, two E0224 reads hover no value"


SPREAD_LITERAL = pathlib.Path("spread-literal")

#: (0-based line of a `let` bound to a literal with a spread, the hover its
#: name gives, the line of the read below it, the code check gives there).
SPREAD_ROWS = [
    (11, "{ n: int, a: string, z: bool }", 12, None),  # { ...r, z: true, }
    (16, "{ n: string, a: string }", 17, None),        # { ...r, n: "s", }
    (21, None, 22, None),                              # { ...e, z: 1, }, e opaque
    (26, "{ n: int, a: string }", 27, "E0210"),        # { ...r, } then v.zz
]


def case_a_spread_literal_hovers_as_its_merge() -> tuple[bool, str]:
    """A binding of an object literal with a spread hovers as the merge of
    its sources, and a read of a field the merge lacks is E0210 (G783). A
    spread the checker does not read hovers as no type, and nothing is
    refused through it.

    The merge is typed in one place, the checker, so the hover and the
    verdict on the read below it come from the same answer.
    """
    sites = error_sites(CORPUS / SPREAD_LITERAL)
    for line, want, read, code in SPREAD_ROWS:
        h = call(CORPUS / SPREAD_LITERAL, "glyph_hover", {"path": "src/main.glyph", "line": line, "character": 6})
        if isinstance(h, dict) and "error" in h:
            return False, f"line {line + 1}: hover refused: {h['error'][:120]}"
        if h != want:
            return False, f"line {line + 1}: the binding hovers as {h!r}, expected {want!r}"
        drawn = {s[2] for s in sites if s[0] == "main.glyph" and s[1] == read}
        if drawn != ({code} if code else set()):
            return False, f"line {read + 1}: check draws {sorted(drawn)}, expected {code or 'nothing'}"
    others = {s for s in sites if s[1] not in {r[2] for r in SPREAD_ROWS}}
    if others:
        return False, f"the corpus drew other errors: {sorted(others)}"
    return True, "three merged bindings hover their merge, one opaque spread hovers no type, one E0210"


ABSENT_READ = pathlib.Path("absent-read")

#: The reads in the absent-read corpus, as (1-based line, the read as
#: written). The first five are handled on the spot; the rest are E0235.
ABSENT_READS = [
    (22, "r.f"), (23, "n?.f"), (24, "r.o?.f"), (25, "r.f"),
    (30, "r.f"), (31, "n?.f"), (32, "r.o?.f"), (33, "r.f"), (34, "n?.f"), (35, "r.o?.f"), (36, "r.f"),
    (40, "r.n"), (47, "r.f"),
]


def absent_read_positions() -> list[tuple[int, int]]:
    """Each read in ABSENT_READS as (0-based line, 0-based character of its
    last character), found in the corpus source."""
    lines = (CORPUS / ABSENT_READ / "src" / "main.glyph").read_text().split("\n")
    out = []
    for line, text in ABSENT_READS:
        col = lines[line - 1].find(text)
        if col < 0:
            raise SystemExit(f"absent-read corpus line {line} no longer holds `{text}`")
        out.append((line - 1, col + len(text) - 1))
    return out


def case_a_read_that_may_be_absent_never_hovers_bare() -> tuple[bool, str]:
    """Hover on a read that may be absent names its type and says it may be
    absent, the same text for an optional read and a `?.` chain, and never
    prints the bare type (G393, D102).

    The value is the field's type or `undefined`. Hover that said `string`
    for it would claim the absent case away, the claim the checker refuses
    to make anywhere else.
    """
    seen = set()
    for line, ch in absent_read_positions():
        h = call(CORPUS / ABSENT_READ, "glyph_hover", {"path": "src/main.glyph", "line": line, "character": ch})
        if isinstance(h, dict) and "error" in h:
            return False, f"line {line + 1}: hover refused: {h['error'][:120]}"
        if not isinstance(h, str) or not h.endswith(", or absent (D102)"):
            return False, f"line {line + 1}: a read that may be absent hovers as {h!r}"
        seen.add(h)
    return True, f"{len(ABSENT_READS)} reads each hover as their type, or absent ({len(seen)} distinct texts)"


def case_e0235_check_agent_and_fix_agree() -> tuple[bool, str]:
    """`check`, `--agent` and `glyph fix` agree on every E0235 (G393, D102).

    Only a `match` on an optional read whose arms are `Some` and `None` has a
    repair, and there `alternatives` is exactly the rewrite `glyph fix`
    writes. Every other E0235 has no alternatives and no fix. Where the name
    the rewrite calls through is taken (`fixa.glyph` declares `option`,
    `fixb.glyph` has a parameter of that name), the same shape has no
    alternatives, and `glyph fix` declines it and leaves the file alone.
    """
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=CORPUS / ABSENT_READ, timeout=300)
    every = [d for d in json.loads(proc.stdout).get("diagnostics") or [] if d.get("code") == "E0235"]
    taken = [d for d in every if d.get("file") in ("fixa.glyph", "fixb.glyph")]
    diags = [d for d in every if d.get("file") == "main.glyph"]
    if len(taken) != 2 or any(d.get("alternatives") is not None or d.get("alternatives_kind") is not None for d in taken):
        return False, f"where `option` is taken, E0235 still names a rewrite: {[(d['file'], d.get('alternatives')) for d in taken]}"
    want_lines = {line for line, _ in ABSENT_READS[4:]}
    lines = {d["range"]["start"]["line"] for d in diags}
    if lines != want_lines or len(diags) != len(want_lines):
        return False, f"E0235 lines {sorted(lines)} ({len(diags)} reports), expected {sorted(want_lines)}"
    for d in diags:
        line = d["range"]["start"]["line"]
        if line == 40:
            if d.get("alternatives") != ["option.from_optional(r.n)"] or d.get("alternatives_kind") != "rewrite":
                return False, f"line 40: alternatives {d.get('alternatives')} ({d.get('alternatives_kind')})"
        elif d.get("alternatives") is not None or d.get("alternatives_kind") is not None:
            return False, f"line {line}: alternatives {d.get('alternatives')} where no repair is determined"
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "p"
        shutil.copytree(CORPUS / ABSENT_READ, work)
        before = {f: (work / "src" / f).read_text() for f in ("fixa.glyph", "fixb.glyph")}
        fix = subprocess.run([str(BIN), "fix", "src"], capture_output=True, text=True, cwd=work, timeout=300)
        out = fix.stdout + fix.stderr
        if out.count("applied E0235") != 1 or out.count("declined E0235") != 2:
            return False, f"glyph fix did not apply the one repair and decline the two taken ones: {out[-400:]}"
        if any((work / "src" / f).read_text() != t for f, t in before.items()):
            return False, "glyph fix changed a file whose rewrite it declined"
        text = (work / "src" / "main.glyph").read_text()
        if "match option.from_optional(r.n) {" not in text:
            return False, "glyph fix did not write the rewrite --agent named"
        after = {s[1] + 1 for s in error_sites(work) if s[2] == "E0235" and s[0] == "main.glyph"}
        if after != want_lines - {40}:
            return False, f"after the fix, E0235 lines are {sorted(after)}"
    return True, f"{len(every)} E0235: one repair, named by --agent and written by fix; two declined where `option` is taken; the rest have neither"



TYPE_CYCLE = pathlib.Path("type-cycle")


def case_one_declaration_has_one_identity() -> tuple[bool, str]:
    """One declaration has one identity, read back through an import cycle
    or not (G796, D49).

    `a` declares `Choice`, `Pick` and `Box<T>`; `b` imports them back from
    `a` and takes them. In `a`, `check` accepts `a`'s own values at `b`'s
    parameters, `let`, field and `return`, and refuses the same-shape
    declarations of `other`. `glyph_assignable` asked from `b` gives the same
    verdicts, and `glyph_signatures` asked from `a` puts `b`'s function in
    EXACT for `a`'s own type and never for `other`'s.
    """
    # `error_sites` keeps one entry per line and code: the three refusals of
    # `other`'s declarations share line 21.
    sites = error_sites(CORPUS / TYPE_CYCLE)
    if sites != {("a.glyph", 20, "E0211")}:
        return False, f"check errors {sorted(sites)}, expected E0211 on line 21 only"
    for frm, to, verdict in [("a::Choice", "Choice", "COMPATIBLE"), ("a::Pick", "Pick", "COMPATIBLE"),
                             ("other::Choice", "Choice", "WILL_FAIL"), ("other::Pick", "Pick", "WILL_FAIL")]:
        a = call(CORPUS / TYPE_CYCLE, "glyph_assignable", {"path": "src/b.glyph", "from": frm, "to": to})
        if not isinstance(a, dict) or a.get("verdict") != verdict:
            got = a.get("verdict") if isinstance(a, dict) else a
            return False, f"assignable {frm} -> {to} in b is {got}, expected {verdict}"
    for query, entity, exact in [("fn(Choice) -> int", "b::take", True), ("fn(Pick) -> int", "b::pick", True),
                                 ("fn(Box<int>) -> int", "b::open", True), ("fn(other.Choice) -> int", "b::take", False)]:
        ans = signatures(CORPUS / TYPE_CYCLE, query, path="src/a.glyph")
        tiers = {m.get("entity"): m.get("tier") for m in ans.get("matches") or []}
        if (tiers.get(entity) == "EXACT") != exact:
            return False, f"signatures `{query}` in a: {entity} is {tiers.get(entity)}"
    return True, "check, assignable and signatures agree: a's own types pass back through the cycle, other's are refused"
COALESCE = pathlib.Path("coalesce-default")

#: Each `??` in the coalesce-default corpus, as (1-based line, what hover
#: says at its operator, the code `check` gives it). An accepted `??` hovers
#: as the type D103 gives it; a refused one hovers as nothing.
COALESCES = [
    (10, "number", None), (11, "Nullable<number>", None), (12, "string", None),
    (13, "string", None), (14, "Mode", None), (15, "number", None),
    (20, None, "E0204"), (21, None, "E0204"), (22, None, "E0204"), (23, None, "E0204"),
]


def coalesce_positions() -> list[tuple[int, int]]:
    """The first `??` on each COALESCES line, as (0-based line, character)."""
    lines = (CORPUS / COALESCE / "src" / "main.glyph").read_text().split("\n")
    out = []
    for line, _, _ in COALESCES:
        col = lines[line - 1].find("??")
        if col < 0:
            raise SystemExit(f"coalesce-default corpus line {line} no longer holds a `??`")
        out.append((line - 1, col))
    return out


def case_an_accepted_coalesce_hovers_as_its_type() -> tuple[bool, str]:
    """An accepted `??` hovers as exactly the type D103 gives it, and a
    refused one never does (G432, D103).

    The type is decided once, by the checker, so hover and the verdict read
    the same fact. A refused `??` has no type: hovering one as the left
    side's `T` would claim the default fits.
    """
    sites = error_sites(CORPUS / COALESCE)
    for (line, want, code), (l0, ch) in zip(COALESCES, coalesce_positions()):
        refused = ("main.glyph", line - 1, "E0204") in sites
        if refused != (code == "E0204"):
            return False, f"line {line}: check {'refuses' if refused else 'accepts'} the `??`, expected {code or 'accepted'}"
        h = call(CORPUS / COALESCE, "glyph_hover", {"path": "src/main.glyph", "line": l0, "character": ch})
        if isinstance(h, dict) and "error" in h:
            return False, f"line {line}: hover refused: {h['error'][:120]}"
        if h != want:
            return False, f"line {line}: the `??` hovers as {h!r}, expected {want!r}"
    others = {s for s in sites if s[2] != "E0204"}
    if others:
        return False, f"the corpus drew other errors: {sorted(others)}"
    return True, "six accepted `??` hover as their type, four refused ones hover as nothing"


def case_e0204_at_a_coalesce_default_check_and_agent_agree() -> tuple[bool, str]:
    """`check` and `--agent` report the same E0204 at each refused `??`
    default, `alternatives` is absent, and `glyph fix` writes nothing (G432,
    D103).

    Which value was meant (the comparison, or the bracketed default) is the
    author's, so no repair is determined, and naming one would be a guess.
    """
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=CORPUS / COALESCE, timeout=300)
    diags = [d for d in json.loads(proc.stdout).get("diagnostics") or [] if d.get("code") == "E0204"]
    agent = {(d["range"]["start"]["line"], d["range"]["start"]["col"]) for d in diags}
    text = subprocess.run([str(BIN), "check", "src", "--no-tsc"], capture_output=True, text=True,
                          cwd=CORPUS / COALESCE, timeout=300)
    out = text.stdout + text.stderr
    plain = set()
    for m in re.finditer(r"\[E0204\][^\n]*\n\s*╭─\[ main:(\d+):(\d+) \]", out):
        plain.add((int(m.group(1)), int(m.group(2))))
    want = {line for line, _, code in COALESCES if code == "E0204"}
    if {line for line, _ in agent} != want or agent != plain or len(diags) != len(want):
        return False, f"--agent E0204 at {sorted(agent)}, check at {sorted(plain)}, expected lines {sorted(want)}"
    for d in diags:
        if d.get("alternatives") is not None or d.get("alternatives_kind") is not None:
            return False, f"line {d['range']['start']['line']}: alternatives {d.get('alternatives')}"
    precedence = [d for d in diags if "binds looser than" in (d.get("help") or "")]
    if len(precedence) != 1:
        return False, f"{len(precedence)} E0204 name the precedence, expected the comparison only"
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "p"
        shutil.copytree(CORPUS / COALESCE, work)
        before = (work / "src" / "main.glyph").read_text()
        subprocess.run([str(BIN), "fix", "src"], capture_output=True, text=True, cwd=work, timeout=300)
        if (work / "src" / "main.glyph").read_text() != before:
            return False, "glyph fix rewrote a refused `??` default"
    return True, f"{len(diags)} E0204 at the same places in check and --agent, none with alternatives, fix writes nothing"



EXAMPLE_POSITIONS = pathlib.Path("example-positions")


def case_example_diagnostics_sit_in_the_annotation() -> tuple[bool, str]:
    """Every diagnostic of the example gate's build sits in the annotation or
    fence of the declaration it names, or has no range and says why (G808).

    The gate compiles a copy of the file with each test appended as a
    function. A position in that copy is a line the author never wrote, so
    reporting one is a manufactured answer. For E0103 the range covers exactly
    the unresolved name. No rendering names the generated wrapper.
    """
    project = CORPUS / EXAMPLE_POSITIONS
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=project, timeout=300)
    body = json.loads(proc.stdout)
    if body.get("diagnostics"):
        return False, f"the program's own diagnostics changed: {body['diagnostics']}"
    compiled = [f for f in body.get("examples", {}).get("failures", []) if f.get("kind") == "compile"]
    if len(compiled) != 6:
        return False, f"{len(compiled)} compile failures, expected 6"
    for f in compiled:
        d = f.get("diagnostic") or {}
        text = f.get("detail", "")
        if "__glyph_example_" in text + (d.get("help") or "") or "__glyph_run_" in text + (d.get("help") or ""):
            return False, f"{f.get('entity')}: names a generated wrapper"
        module, decl = (f.get("entity") or "::").split("::")
        source = (project / "src" / f"{module}.glyph").read_text()
        lines = source.split("\n")
        r = d.get("range")
        if r is None:
            if not d.get("range_absent"):
                return False, f"{f.get('entity')}: no range and no reason"
            continue
        decl_line = next((i + 1 for i, l in enumerate(lines) if re.match(rf"^(pub )?(async )?fn {decl}\b", l)), None)
        if decl_line is None:
            return False, f"no declaration {decl} in {module}"
        closes = [i + 1 for i, l in enumerate(lines[:decl_line - 1]) if l == "}" or l.startswith("import ")]
        floor = max(closes, default=0)
        if not (floor < r["start"]["line"] <= r["end"]["line"] < decl_line):
            return False, f"{f.get('entity')} {d.get('code')}: lines {r['start']['line']}-{r['end']['line']} are not in its annotation ({floor + 1}-{decl_line - 1})"
        if f"{module}:{r['start']['line']}:{r['start']['col']} ]" not in text:
            return False, f"{f.get('entity')} {d.get('code')}: rendered somewhere other than its range"
        covered = source.encode()[r["start"]["offset"]:r["end"]["offset"]].decode()
        if d.get("code") == "E0103":
            name = re.search(r"unresolved name `([^`]+)`", d.get("message", ""))
            if not name or covered != name.group(1):
                return False, f"{f.get('entity')}: E0103 covers {covered!r}, message {d.get('message')!r}"
    return True, f"{len(compiled)} example diagnostics, each in its own annotation or fence"


DEAD_COALESCE = pathlib.Path("dead-coalesce")

#: The E0268 sites in the dead-coalesce corpus, as (1-based line, the
#: `??` as written, the left side it leaves).
DEAD_COALESCES = [(11, "k ?? 0", "k"), (12, "xs[i] ?? \"none\"", "xs[i]"), (13, "ENGINES[e] ?? d", "ENGINES[e]")]


def case_e0268_alternatives_are_the_removal_fix_writes() -> tuple[bool, str]:
    """E0268's `alternatives` is exactly the left side the removal of
    ` ?? d` leaves, and `glyph fix` writes that removal and nothing else
    (G432, D103).

    The value is the left side either way, so the repair is determined. A
    `??` on a type parameter, on `unknown` or on a `Nullable` draws nothing,
    and a second `glyph fix` changes nothing.
    """
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=CORPUS / DEAD_COALESCE, timeout=300)
    every = [d for d in json.loads(proc.stdout).get("diagnostics") or [] if d.get("severity") == "error"]
    got = sorted((d["range"]["start"]["line"], d.get("code"), tuple(d.get("alternatives") or ()), d.get("alternatives_kind"))
                 for d in every)
    want = sorted((line, "E0268", (left,), "rewrite") for line, _, left in DEAD_COALESCES)
    if got != want:
        return False, f"errors {got}, expected {want}"
    with tempfile.TemporaryDirectory() as tmp:
        work = pathlib.Path(tmp) / "p"
        shutil.copytree(CORPUS / DEAD_COALESCE, work)
        source = (work / "src" / "main.glyph").read_text()
        expected = source
        for _, written, left in DEAD_COALESCES:
            expected = expected.replace(written, left, 1)
        fix = subprocess.run([str(BIN), "fix", "src"], capture_output=True, text=True, cwd=work, timeout=300)
        out = fix.stdout + fix.stderr
        if out.count("applied E0268") != len(DEAD_COALESCES) or "declined" in out:
            return False, f"glyph fix did not apply each removal once: {out[-400:]}"
        after = (work / "src" / "main.glyph").read_text()
        if after != expected:
            return False, "glyph fix wrote something other than the removals --agent named"
        subprocess.run([str(BIN), "fix", "src"], capture_output=True, text=True, cwd=work, timeout=300)
        if (work / "src" / "main.glyph").read_text() != after:
            return False, "a second glyph fix changed the file"
        if error_sites(work):
            return False, f"after the fix the corpus has errors: {sorted(error_sites(work))}"
    return True, f"{len(DEAD_COALESCES)} E0268, each with the removal as its one alternative, written by fix and nothing else"


EQ_OVERLAP = pathlib.Path("eq-overlap")

#: Every `==` and `!=` in the eq-overlap corpus whose operand types are
#: decided, as (1-based line, left operand type, right operand type), each
#: spelled as `glyph_assignable` reads it in that file.
EQ_SITES = [
    (14, "UserId", "string"), (15, "UserId", "AccountId"), (16, "UserId", "Uid"),
    (17, "Mode", "string"), (18, "int", "string"), (19, "int", "number"),
    (20, "Option<int>", "string"), (21, "Array<int>", "Array<string>"),
    (22, "Result<int, string>", "int"), (23, "Email", "string"), (24, "Nullable<int>", "int"),
    (25, "bigint", "number"), (26, "Mode", "\"read\""), (27, "Mode", "\"zzz\""),
    (28, "UserId", "Code"),
    # A constructor is typed since 0.1.255 (G344), so `Some(s)` and
    # `Some("x")` are `Option<string>` operands.
    (29, "Option<UserId>", "Option<string>"), (30, "Option<int>", "Option<string>"),
    # A constructor operand takes the other operand's type as its result
    # context (G887), so a literal that type admits stays a literal.
    (49, "Result<Mode, string>", "Result<\"read\", never>"), (50, "Result<\"read\", never>", "Result<Mode, string>"),
    (51, "Result<Mode, string>", "Result<\"zzz\", never>"), (52, "Result<\"zzz\", never>", "Result<Mode, string>"),
    (53, "Result<Mode, string>", "Result<int, never>"), (54, "Option<Mode>", "Option<\"write\">"),
    # An object- or array-literal operand keeps its written literals (D30):
    # it is not a binding, so nothing widens them (G887).
    (61, "Array<Mode>", "Array<\"read\">"), (62, "Array<\"zzz\">", "Array<Mode>"),
    (63, "Tagged", "{ mode: \"write\", }"), (64, "{ mode: \"zzz\", }", "Tagged"),
]

#: Comparisons with an undecided part, as (line, left, right, refused). An
#: undecided part leaves a comparison unjudged unless the container's kind
#: alone decides it (record 361): a primitive against an `Array`, an
#: `Option`, a `Result` or a tagged union is refused whatever its element
#: is, and a record with an undecided field is not judged, though
#: `glyph_assignable` reads that record as failing both ways.
EQ_UNDECIDED_SITES = [
    # `T` is spelled `unknown` for `glyph_assignable`, which reads a type at
    # file scope, where `h`'s parameter is not in sight.
    (41, "Array<unknown>", "string", True), (42, "Option<unknown>", "string", True),
    (43, "{ v: unknown }", "string", False), (44, "Result<unknown, string>", "int", True),
]

#: The refused comparisons whose operands are two declared records of one
#: shape, kept apart only by declaration identity (D49). Their E0270 says so
#: and does not claim a result (G826); every other E0270 says "always".
EQ_SAME_SHAPE = {15}


def case_eq_overlap_is_assignable_both_ways() -> tuple[bool, str]:
    """E0270 is reported at a comparison exactly when `glyph_assignable`
    answers WILL_FAIL in both directions for its two operand types (G820).

    The checker's rule is the relation run both ways, so the two surfaces
    give one answer: an UNDETERMINED pairing (a refinement against its base)
    draws nothing. No E0270 names a type parameter or `unknown`. A
    comparison with an undecided part is judged only where the container's
    kind decides it, and is then named by that kind (record 361).
    """
    project = CORPUS / EQ_OVERLAP
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=project, timeout=300)
    every = json.loads(proc.stdout).get("diagnostics") or []
    if any(d.get("code") != "E0270" for d in every):
        return False, f"other diagnostics: {[(d.get('code'), d.get('message')) for d in every if d.get('code') != 'E0270']}"
    refused = {d["range"]["start"]["line"]: d for d in every}
    for d in every:
        if re.search(r"`(T|unknown)`", d.get("message", "")) or d.get("alternatives"):
            return False, f"line {d['range']['start']['line']}: {d.get('message')} (alternatives {d.get('alternatives')})"
    for line, left, right in EQ_SITES:
        ways = [assignable(project, left, right).get("verdict"), assignable(project, right, left).get("verdict")]
        fails = ways == ["WILL_FAIL", "WILL_FAIL"]
        if fails != (line in refused):
            return False, f"line {line} `{left}` against `{right}`: assignable {ways}, E0270 {'present' if line in refused else 'absent'}"
    for line, left, right, want in EQ_UNDECIDED_SITES:
        if want != (line in refused):
            return False, f"line {line} `{left}` against `{right}`: E0270 {'present' if line in refused else 'absent'}, want {'present' if want else 'absent'}"
        if want:
            ways = [assignable(project, left, right).get("verdict"), assignable(project, right, left).get("verdict")]
            if ways != ["WILL_FAIL", "WILL_FAIL"]:
                return False, f"line {line} `{left}` against `{right}` is refused while assignable answers {ways}"
    stray = sorted(set(refused) - {line for line, _, _ in EQ_SITES} - {s[0] for s in EQ_UNDECIDED_SITES})
    if stray:
        return False, f"E0270 at lines with no decided comparison: {stray}"
    for line, d in refused.items():
        message = d.get("message", "")
        same = "two different declared types (D49)" in message
        always = "is always" in message
        if (line in EQ_SAME_SHAPE) != same or same == always:
            return False, f"line {line}: wording {message!r}"
    return True, (f"{len(EQ_SITES) + len(EQ_UNDECIDED_SITES)} comparisons, {len(refused)} E0270, each where assignable fails both ways, "
                  f"{len(EQ_SAME_SHAPE)} worded as two declarations of one shape")


CONSTRUCTOR_TYPES = pathlib.Path("constructor-types")

#: Every constructor value in the constructor-types corpus, by the `let`
#: that holds it, with the type `tsc` gives the emitted value (G344, records
#: 313 and 329): the runtime's `Ok`, `Err` and `None` and the emitter's
#: nullary constants carry `never` where they bind nothing.
CONSTRUCTOR_VALUES = [
    ("c1", "Text(\"a\")"), ("c2", "Blank"), ("c3", "Some(1)"), ("c4", "Some(\"a\")"),
    ("c5", "Ok(2)"), ("c6", "Err(\"x\")"), ("c7", "None"), ("c8", "Full(1)"), ("c9", "Empty"),
    ("c10", "L(1)"), ("c11", "Some(Text(s))"),
]

#: Reads `tsc`'s type for each value in place, off the checker, in the
#: emitted program (as the inference probe does, G848), and holds it to the
#: type Glyph's hover gives, written beside the program as the annotation of
#: a declaration, with `tsc`'s relation both ways.
CONSTRUCTOR_ORACLE = r"""
const ts = require(process.argv[1]);
const fs = require("fs");
const path = require("path");
const req = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const cfg = ts.readConfigFile(path.join(req.out, "tsconfig.json"), ts.sys.readFile);
const parsed = ts.parseJsonConfigFileContent(cfg.config, ts.sys, req.out);
const program = ts.createProgram(parsed.fileNames, parsed.options, ts.createCompilerHost(parsed.options));
const checker = program.getTypeChecker();
const sf = program.getSourceFiles().find((f) => f.fileName.endsWith("/main.ts"));
const decls = {};
const visit = (n) => {
  if (ts.isVariableDeclaration(n) && ts.isIdentifier(n.name)) decls[n.name.text] = n;
  ts.forEachChild(n, visit);
};
visit(sf);
const out = {};
for (const name of req.names) {
  const d = decls[name];
  const h = decls["H" + name];
  if (!d) { out[name] = { problem: "the emitted program has no `" + name + "`" }; continue; }
  if (d.type) { out[name] = { problem: "the emitter annotates `" + name + "`, which the source does not" }; continue; }
  const t = checker.getTypeAtLocation(d.name);
  const r = { tsc: checker.typeToString(t), any: (t.flags & ts.TypeFlags.Any) !== 0 };
  if (h && h.type) {
    const g = checker.getTypeFromTypeNode(h.type);
    r.equal = checker.isTypeAssignableTo(t, g) && checker.isTypeAssignableTo(g, t);
  }
  out[name] = r;
}
process.stdout.write(JSON.stringify(out));
"""


def case_constructor_types() -> tuple[bool, str]:
    """Hover on every constructor value equals `tsc`'s type for it, read in
    place off the checker in the emitted program, or is null with the reason
    "undecided type parameter" (G344, records 313 and 329).

    The values are bound by unannotated `let`s, so the emitted program gives
    each the context the source does and no other; an emitted annotation is
    a refusal. Glyph's hover is written as TypeScript (`int` as `number`) as
    the annotation of a declaration beside the program, and the two types
    are held to each other with `tsc`'s relation in both directions. None
    of these values leaves a type parameter undecided, so a null hover here
    is a failure.
    """
    sys.path.insert(0, str(ROOT / "scripts"))
    import fuzz_inference as F

    src = CORPUS / CONSTRUCTOR_TYPES / "src" / "main.glyph"
    lines = src.read_text().split("\n")
    hovers = {}
    for name, text in CONSTRUCTOR_VALUES:
        line = next((i for i, l in enumerate(lines) if l.strip() == f"let {name} = {text}"), None)
        if line is None:
            return False, f"the corpus no longer holds `let {name} = {text}`"
        h = call(CORPUS / CONSTRUCTOR_TYPES, "glyph_hover",
                 {"path": "src/main.glyph", "line": line, "character": lines[line].index(name) + 1})
        if not isinstance(h, str):
            return False, f"`{text}` hovers {h!r}; no type parameter is undecided there"
        hovers[name] = h
    work = pathlib.Path(tempfile.mkdtemp(prefix="exact-ctor-"))
    try:
        extra = ""
        for name, _ in CONSTRUCTOR_VALUES:
            ts_ty = F.display_to_ts(hovers[name])
            if ts_ty is None:
                return False, f"hover `{hovers[name]}` on `{name}` is not a type the probe can write"
            extra += F.typed_decl(f"H{name}", ts_ty)
        shutil.copytree(CORPUS / CONSTRUCTOR_TYPES, work / "p")
        (work / "p" / "src" / "main.glyph").write_text(src.read_text().rstrip("\n") + "\n\n" + extra)
        r = subprocess.run([str(BIN), "build", "--no-tsc", "--no-test", "--out", str(work / "out"), "src"],
                           capture_output=True, text=True, cwd=work / "p", timeout=300)
        if r.returncode != 0:
            return False, f"the corpus with the hover declarations does not build: {(r.stdout + r.stderr)[-300:]}"
        req = work / "req.json"
        req.write_text(json.dumps({"out": str(work / "out"), "names": [n for n, _ in CONSTRUCTOR_VALUES]}))
        r = subprocess.run(["node", "-e", CONSTRUCTOR_ORACLE, str(F.typescript_module()), str(req)],
                           capture_output=True, text=True, timeout=300)
        if r.returncode != 0:
            return False, f"the checker read failed: {r.stderr[-300:]}"
        got = json.loads(r.stdout)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    for name, text in CONSTRUCTOR_VALUES:
        g = got.get(name, {})
        if "problem" in g:
            return False, f"`{text}`: {g['problem']}"
        if g.get("any"):
            return False, f"`{text}`: `tsc` reads `any`, which no hover can equal"
        if not g.get("equal"):
            return False, f"`{text}` hovers `{hovers[name]}`, and `tsc` gives `{g.get('tsc')}`"
    shown = ", ".join(f"{t} `{hovers[n]}`" for n, t in CONSTRUCTOR_VALUES[4:7] + CONSTRUCTOR_VALUES[8:9])
    return True, f"{len(CONSTRUCTOR_VALUES)} constructor values hover `tsc`'s type, {shown}"


ORDER_OPERANDS = pathlib.Path("order-operands")

#: Every `<`, `<=`, `>` and `>=` in the order-operands corpus whose operand
#: types are decided, as (1-based line, left operand type, right operand
#: type), each spelled as `glyph_assignable` reads it in that file.
ORDER_SITES = [
    (14, "Instant", "string"), (15, "int", "string"), (16, "Instant", "Moment"),
    (17, "int", "number"), (18, "string", "Mode"), (19, "Mode", "\"zzz\""),
    (20, "bigint", "number"), (21, "bigint", "bigint"), (22, "Option<int>", "int"),
    (23, "Email", "string"), (24, "Nullable<int>", "int"), (25, "Status", "Status"),
    (26, "bool", "bool"), (27, "Array<int>", "Array<int>"),
]

#: Sites whose operand is a `where` refinement, which `glyph_assignable`
#: answers UNDETERMINED against every primitive, with whether E0272 is
#: expected. `Email` refines `string`, so it orders as one.
ORDER_REFINED = {23: False}

#: The kinds an ordering takes, each spelled as a type `glyph_assignable`
#: reads.
ORDER_KINDS = ("number", "bigint", "string")


def case_order_operands_are_one_kind() -> tuple[bool, str]:
    """E0272 is reported at an ordering exactly when its two operand types
    are decided and are not of one orderable kind (G823).

    An operand's kind is read from the relation, independently of the
    checker's own classifier: the one of `number`, `bigint` and `string` that
    `glyph_assignable` answers COMPATIBLE for it. The relation has no rule for
    a `where` refinement against a primitive and answers UNDETERMINED, so a
    site with such an operand is held to the verdict `ORDER_REFINED` states
    for it instead. Two operands with the same
    kind are accepted, and so are a `bigint` and a `number` (D38); an operand with no kind, or two with different kinds,
    draw E0272. No E0272 names a type parameter or `unknown`; the orderings
    over those are not judged.
    """
    project = CORPUS / ORDER_OPERANDS
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--agent"], capture_output=True, text=True,
                          cwd=project, timeout=300)
    every = json.loads(proc.stdout).get("diagnostics") or []
    if any(d.get("code") != "E0272" for d in every):
        return False, f"other diagnostics: {[(d.get('code'), d.get('message')) for d in every if d.get('code') != 'E0272']}"
    refused = {d["range"]["start"]["line"]: d for d in every}
    for d in every:
        if re.search(r"`(T|unknown)`", d.get("message", "")) or d.get("alternatives"):
            return False, f"line {d['range']['start']['line']}: {d.get('message')} (alternatives {d.get('alternatives')})"
    kinds: dict[str, list[str]] = {}

    def kind_of(ty: str) -> list[str]:
        if ty not in kinds:
            verdicts = [assignable(project, ty, k).get("verdict") for k in ORDER_KINDS]
            kinds[ty] = [k for k, v in zip(ORDER_KINDS, verdicts) if v == "COMPATIBLE"]
            if not kinds[ty] and "UNDETERMINED" in verdicts:
                kinds[ty] = ["undetermined"]
        return kinds[ty]

    for line, left, right in ORDER_SITES:
        lk, rk = kind_of(left), kind_of(right)
        if "undetermined" in lk + rk:
            if line not in ORDER_REFINED:
                return False, f"line {line}: `{left}` against `{right}` is undetermined and has no stated verdict"
            if ORDER_REFINED[line] != (line in refused):
                return False, f"line {line}: E0272 {'present' if line in refused else 'absent'}, stated {ORDER_REFINED[line]}"
            continue
        if len(lk) > 1 or len(rk) > 1:
            return False, f"line {line}: an operand with two kinds: {left} {lk}, {right} {rk}"
        numeric = {"number", "bigint"}
        accepted = bool(lk) and bool(rk) and (lk == rk or set(lk) | set(rk) <= numeric)
        if accepted == (line in refused):
            return False, f"line {line} `{left}` against `{right}`: kinds {lk} and {rk}, E0272 {'present' if line in refused else 'absent'}"
    stray = sorted(set(refused) - {line for line, _, _ in ORDER_SITES})
    if stray:
        return False, f"E0272 at lines with no decided ordering: {stray}"
    return True, f"{len(ORDER_SITES)} orderings, {len(refused)} E0272, each where the operands are not of one kind"


VARIANTS_THROUGH_ALIAS = pathlib.Path("variants-through-alias")

#: Each spelling a union is asked under, as (file, name): the union itself,
#: a second name beside it, a chained second name, and a second name in the
#: importing module (D46).
VARIANT_SPELLINGS = [
    ("src/status.glyph", "Status"),
    ("src/status.glyph", "Standing"),
    ("src/status.glyph", "Held"),
    ("src/view.glyph", "Local"),
]


def case_variants_through_alias() -> tuple[bool, str]:
    """`glyph_variants` on a second name of a union gives the union's site
    set, and the answer names the union (G818).

    The relation files a site over a second name under the declaration it
    names, so the same set is the exact answer for every spelling; before
    0.1.244 the second name answered zero sites. `glyph_impact` with
    `add_variant` on a second name gives the verdicts it gives on the union.
    """
    project = CORPUS / VARIANTS_THROUGH_ALIAS
    union = "status::Status"
    expected = None
    for path, name in VARIANT_SPELLINGS:
        a = ask(project, path, name)
        if "error" in a:
            return False, f"{name}: refused: {a['error']}"
        got = sorted((s.get("declaration"), s.get("line")) for s in a.get("sites", []))
        if a.get("type", {}).get("declaration") != union:
            return False, f"{name}: answered for {a.get('type', {}).get('declaration')}"
        named = (a.get("second_name") or {}).get("names")
        if (name == "Status") != (named is None) or (named is not None and named != union):
            return False, f"{name}: second_name {a.get('second_name')}"
        if expected is None:
            expected = got
        elif got != expected:
            return False, f"{name}: sites {got}, the union's are {expected}"
    if not expected:
        return False, "the union answered no sites"
    on_union = verdicts_of(impact(project, union, {"kind": "add_variant", "variant": "Pending"}))
    on_alias = verdicts_of(impact(project, "status::Standing", {"kind": "add_variant", "variant": "Pending"}))
    if not on_union or on_alias != on_union:
        return False, f"impact: on the second name {on_alias}, on the union {on_union}"
    return True, f"{len(VARIANT_SPELLINGS)} spellings, {len(expected)} sites each, impact agrees"


#: The pairs in `src/pairs.glyph`: a match over a second name (`<shape>_alias`)
#: beside the same match with the type written out (`<shape>_inline`), and the
#: declaration both are filed under.
MATCH_PAIRS = [
    ("local", "status::Status"),
    ("imported", "status::Status"),
    ("namespace", "status::Status"),
    ("chained", "status::Status"),
    ("generic", "std/option::Option"),
    ("option", "std/option::Option"),
    ("result", "std/result::Result"),
]

#: Each match's last arm, dropped in the second state and followed by an
#: `else` in the third.
LAST_ARMS = ["    status.Closed => 2,\n", "    None => 0,\n", "    Err(e) => 0,\n"]


def replace_each(text: str, edits: list[tuple[str, str]]) -> str:
    """`text` with each `(old, new)` replaced everywhere, in order."""
    for old, new in edits:
        assert old in text, old
        text = text.replace(old, new)
    return text


def pair_sites(project: pathlib.Path):
    """Every coverage site in pairs.glyph, as {declaration: (union, state,
    arms, missing)}, read off `glyph_variants` on each union, or an error."""
    out = {}
    for path, name in (("src/status.glyph", "Status"), ("src/pairs.glyph", "Option"),
                       ("src/pairs.glyph", "Result")):
        a = ask(project, path, name)
        if "error" in a:
            return f"{name}: refused: {a['error'][:160]}"
        union = a.get("type", {}).get("declaration")
        for s in a.get("sites", []):
            if s.get("module") == "pairs":
                out[s["declaration"]] = (union, s.get("state"), json.dumps(s.get("arms")),
                                         tuple(s.get("missing") or []))
    return out


def pair_errors(project: pathlib.Path) -> dict:
    """`check --no-tsc --json` errors in pairs.glyph, as {line: [(code,
    message)]}, 1-based."""
    proc = subprocess.run([str(BIN), "check", "src", "--no-tsc", "--json"],
                          capture_output=True, text=True, cwd=project, timeout=300)
    out: dict = {}
    for d in json.loads(proc.stdout).get("diagnostics") or []:
        if d.get("severity", "error") == "error" and d.get("file") in ("pairs", "pairs.glyph"):
            out.setdefault(d["range"]["start"]["line"], []).append((d.get("code"), d.get("message")))
    return out


def case_match_through_alias_is_the_written_match() -> tuple[bool, str]:
    """A match over a second name draws what the same match over the type
    written out draws, and files the same coverage site (G827, G828, D46):
    local, named-import, namespace and chained second names of a union, a
    generic second name of `Option`, and second names of `Option` and
    `Result`.

    Three states of one corpus: as written (no error, both sites
    exhaustive), with every match's last arm dropped (the same E0200 on both
    lines, both sites declined with the same missing variant), and with an
    `else` after every arm (no error, both sites with a catch-all). Before
    0.1.245 the dropped arm drew nothing over the cross-module, generic,
    `Option` and `Result` second names, and no site was filed for them.
    """
    project = CORPUS / VARIANTS_THROUGH_ALIAS
    text = (project / "src" / "pairs.glyph").read_text()
    states = (
        ("as written", [], []),
        ("last arm dropped", [(a, "") for a in LAST_ARMS], ["E0200"]),
        ("else added", [(a, a + "    else => 9,\n") for a in LAST_ARMS], []),
    )
    with tempfile.TemporaryDirectory() as tmp:
        for label, edits, want in states:
            work = pathlib.Path(tmp) / label.replace(" ", "-") / project.name
            shutil.copytree(project, work)
            edited = replace_each(text, edits)
            (work / "src" / "pairs.glyph").write_text(edited)
            # The match starts on the line after its `pub fn`.
            lines = {m.group(1): edited[:m.start()].count("\n") + 2
                     for m in re.finditer(r"^pub fn (\w+)\(", edited, re.M)}
            sites = pair_sites(work)
            if isinstance(sites, str):
                return False, f"{label}: {sites}"
            errors = pair_errors(work)
            for shape, union in MATCH_PAIRS:
                alias, inline = f"pairs::{shape}_alias", f"pairs::{shape}_inline"
                a, w = sites.get(alias), sites.get(inline)
                if a is None or w is None:
                    return False, f"{label}, {shape}: no site for {alias if a is None else inline}"
                if a != w or a[0] != union:
                    return False, f"{label}, {shape}: alias site {a}, written site {w}"
                ea = errors.get(lines[f"{shape}_alias"], [])
                ew = errors.get(lines[f"{shape}_inline"], [])
                if ea != ew:
                    return False, f"{label}, {shape}: alias draws {ea}, written draws {ew}"
                if [c for c, _ in ea] != want:
                    return False, f"{label}, {shape}: draws {ea}, expected {want}"
    return True, f"{len(MATCH_PAIRS)} pairs agree in {len(states)} states"


ALIAS_SPELLING = pathlib.Path("alias-spelling")

#: The pairs in the alias-spelling corpus, as (shape, the alias spelling's
#: binding, the written spelling's binding). A binder pair names the
#: unannotated `let` holding a generic call's result; a slot pair names the
#: annotated `let` whose slot a function value is compared against.
BINDER_PAIRS = [
    ("a second name of a container", "container_v", "container_w"),
    ("a generic second name", "generic_v", "generic_w"),
    ("a chained second name", "chained_v", "chained_w"),
    ("an imported second name", "imported_v", "imported_w"),
    ("a function-type alias", "fn_r", "fn_s"),
]
SLOT_PAIRS = [
    ("a function-type alias", "fn_v", "fn_w"),
    ("a Nullable of a function-type alias", "_nullable_v", "_nullable_w"),
]

#: Each alias beside the type it names, and the types both are asked
#: against in either direction.
ALIAS_BODIES = [
    ("R2", "Result<Acc, string>"),
    ("Res<Acc>", "Result<Acc, string>"),
    ("Chain2", "Result<Acc, string>"),
    ("api.R2", "Result<Acc, string>"),
    ("Handler", "fn(number) -> number"),
    ("MaybeH", "Nullable<fn(number) -> number>"),
]
ALIAS_PARTNERS = [
    "Result<Acc, string>", "Result<Acc, int>", "Result<string, string>", "Acc", "int",
    "fn(number) -> number", "fn(number, number) -> number", "fn(string) -> number",
    "fn(number) -> string", "async fn(number) -> number", "Nullable<fn(number) -> number>",
]


def let_position(project: pathlib.Path, name: str) -> tuple[int, int]:
    """The 0-based line and character of `let <name>` in src/main.glyph."""
    for i, line in enumerate((project / "src" / "main.glyph").read_text().split("\n")):
        at = line.find(f"let {name}")
        if at >= 0:
            return i, at + 4
    raise AssertionError(f"`let {name}` in alias-spelling")


def case_alias_spelling_is_one_answer() -> tuple[bool, str]:
    """A type spelled through a second name gets the answer its written
    spelling gets (G817, G773, D46): the binder's result, the slot's verdict
    and impact's verdict, for a container's second name, a generic one, a
    chained one, an imported one, a function-type alias and a `Nullable` of
    one. `glyph_assignable` gives one answer for an alias and its body
    against every partner, in both directions.

    The corpus checks clean. `width` then gains a parameter in a copy, and
    the alias line and the written line of each function pair draw the same
    code, never none.
    """
    project = CORPUS / ALIAS_SPELLING
    base = error_sites(project)
    if base:
        return False, f"the corpus has errors: {sorted(base)}"
    for shape, alias, written in BINDER_PAIRS:
        hovers = []
        for name in (alias, written):
            line, ch = let_position(project, name)
            h = call(project, "glyph_hover", {"path": "src/main.glyph", "line": line, "character": ch})
            if isinstance(h, dict) and "error" in h:
                return False, f"{shape}: hover on `{name}` refused: {h['error'][:120]}"
            hovers.append(h)
        if not hovers[0] or hovers[0] != hovers[1]:
            return False, f"{shape}: the binding hovers as {hovers[0]!r} and as {hovers[1]!r}"
    fn_pairs = SLOT_PAIRS
    for change in ({"kind": "change_arity", "arity": 2}, {"kind": "change_signature_type"}):
        a = impact(project, "api::width", change)
        if "error" in a:
            return False, f"{change}: refused: {a['error'][:160]}"
        by_line = {e["line"]: e for e in a.get("impact") or [] if e["path"].endswith("main.glyph")}
        for shape, alias, written in fn_pairs:
            got = []
            for name in (alias, written):
                e = by_line.get(let_position(project, name)[0])
                if not e:
                    return False, f"{change}: {shape}: no impact entry at `{name}`"
                got.append((e["verdict"], e.get("diagnostic"), (e.get("slot") or {}).get("kind"),
                            (e.get("slot") or {}).get("type")))
            if got[0] != got[1] or got[0][0] != "WILL_FAIL":
                return False, f"{change}: {shape}: alias {got[0]}, written {got[1]}"
    with tempfile.TemporaryDirectory() as tmp:
        grown = edited_copy(project, "api.glyph", "pub fn width(n: number) -> number {",
                            "pub fn width(n: number, m: number) -> number {", tmp + "/a")
        sites = error_sites(grown)
        for shape, alias, written in fn_pairs:
            codes = [sorted(c for f, l, c in sites if f == "main.glyph" and l == let_position(project, n)[0])
                     for n in (alias, written)]
            if not codes[0] or codes[0] != codes[1]:
                return False, f"{shape}: after the edit the alias line draws {codes[0]}, the written line {codes[1]}"
    for alias, body in ALIAS_BODIES:
        for partner in ALIAS_PARTNERS:
            for frm_a, to_a, frm_b, to_b in ((alias, partner, body, partner), (partner, alias, partner, body)):
                va = assignable(project, frm_a, to_a).get("verdict")
                vb = assignable(project, frm_b, to_b).get("verdict")
                if va is None or va != vb:
                    return False, f"assignable `{frm_a}` to `{to_a}` is {va}, `{frm_b}` to `{to_b}` is {vb}"
    return True, (f"{len(BINDER_PAIRS)} binder results agree, {len(fn_pairs)} slots on impact and on the edit, "
                  f"{len(ALIAS_BODIES)} aliases agree with their bodies against {len(ALIAS_PARTNERS)} types both ways")



IMPLEMENTATION_SITES = CORPUS / "implementation-sites"


def literal_lines(text: str, keys: set) -> list:
    """The 0-based line of every record literal in `text` that ends its line
    with `{` and writes exactly `keys`, one key per line, as the fixture
    writes them. A spread line (`...card,`) among them is passed over."""
    lines = text.splitlines()
    found = []
    for i, line in enumerate(lines):
        head = line.lstrip()
        if not line.rstrip().endswith("{") or head.startswith(("pub fn", "pub type", "fn ")):
            continue
        written = set()
        for inner in lines[i + 1:]:
            if re.match(r"\s*\.\.\.[a-z_]+,", inner):
                continue
            m = re.match(r"\s*([a-z_]+):", inner)
            if not m:
                break
            written.add(m.group(1))
        if written == keys:
            found.append(i)
    return found


def case_implementation_sites() -> tuple[bool, str]:
    """Every listed implementation is a site the checker held to the type, and
    every site it held is listed (0.1.261).

    The evidence is the checker's own refusal, not the listing: each record
    literal in the fixture that writes the record's two keys is copied with
    one key misspelled. Where the checker held the literal to the type, the
    copy fails `check` inside the literal; where it never did (a literal that
    only fits the shape), the copy still passes. The held set must equal the
    listed set, and the unheld literal must be named under `not_counted`.
    """
    a = call(IMPLEMENTATION_SITES, "glyph_implementations", {"entity": "pay::PaymentProcessor"})
    if "error" in a:
        return False, f"refused: {a['error'][:160]}"
    listed = {(i["path"].split("/")[-1], i["range"]["start"]["line"]) for i in a.get("implementations") or []}
    structural = next((n for n in a.get("not_counted") or [] if n.get("class") == "structural"), None)
    if not structural:
        return False, "no `structural` class under not_counted"
    named = {(s["path"].split("/")[-1], s["range"]["start"]["line"]) for s in structural.get("sites") or []}
    held, unheld = set(), set()
    for rel in ("pay.glyph", "shop.glyph"):
        text = (IMPLEMENTATION_SITES / "src" / rel).read_text()
        lines = text.splitlines()
        for line in literal_lines(text, {"charge", "cancel"}):
            key_line = next(j for j in range(line + 1, len(lines)) if "cancel:" in lines[j])
            edited = "\n".join(
                l.replace("cancel:", "cancle:", 1) if j == key_line else l for j, l in enumerate(lines)
            ) + "\n"
            with tempfile.TemporaryDirectory() as tmp:
                work = pathlib.Path(tmp) / "impl"
                shutil.copytree(IMPLEMENTATION_SITES, work)
                (work / "src" / rel).write_text(edited)
                errors = error_sites(work)
            inside = any(f == rel and line <= l <= key_line + 1 for f, l, _ in errors)
            (held if inside else unheld).add((rel, line))
    if len(held) != 5:
        return False, f"the fixture should hold five literals to the type, the checker held {sorted(held)}"
    if held != listed:
        return False, f"listed {sorted(listed)}, the checker held {sorted(held)}"
    if unheld != named:
        return False, f"literals the checker never held {sorted(unheld)}, named under structural {sorted(named)}"
    h = call(IMPLEMENTATION_SITES, "glyph_implementations", {"entity": "pay::Handler"})
    values = sorted(i.get("value") for i in h.get("implementations") or [])
    if values != ["function", "lambda", "lambda"]:
        return False, f"the function type's implementations are {values}"
    return True, f"{len(listed)} listed, {len(held)} held by the checker, {len(unheld)} unheld and named"


PLAN_SITES = CORPUS / "plan-sites"

# One plan per change kind, on the fixture its acceptance names.
PLAN_CASES = [
    (PLAN_SITES, {"entity": "status::Status", "change": "add_variant", "variant": "Refunded"}),
    (PLAN_SITES, {"entity": "status::Status", "change": "remove_variant", "variant": "Paused"}),
    (IMPLEMENTATION_SITES, {"entity": "pay::PaymentProcessor", "change": "add_member", "field": "refund"}),
    (PLAN_SITES, {"entity": "fmt::wrap", "change": "change_signature_type"}),
    (PLAN_SITES, {"entity": "fmt::wrap", "change": "rename", "new_name": "bracket"}),
    (PLAN_SITES, {"entity": "main::unused_helper", "change": "remove"}),
    (PLAN_SITES, {"entity": "fmt::Formatter", "change": "change_field_type", "field": "render"}),
]


def plan_key(site: dict) -> tuple:
    return (site.get("path"), json.dumps(site.get("range"), sort_keys=True))


def plan_source_sites(query: str, a: dict) -> set:
    """Every site one source query's answer returns, read off the answer."""
    found = []
    if query == "impact":
        found += a.get("impact") or []
        for search in a.get("searches") or []:
            found += search.get("excluded") or []
    elif query == "variants":
        for key in ("sites", "nested", "unkeyed"):
            found += a.get(key) or []
    elif query == "references":
        if isinstance(a.get("relations"), dict):
            for name, r in a["relations"].items():
                if name != "GENERATED_FROM":
                    found += r.get("edges") or []
        else:
            found += (a.get("sites") or []) + (a.get("unkeyed") or [])
    elif query == "calls":
        found += a.get("edges") or []
    elif query == "implementations":
        found += a.get("implementations") or []
    elif query == "symbol":
        found.append(a)
    else:
        raise ValueError(f"`{query}` is not a source a plan may cite")
    return {plan_key(s) for s in found}


def case_plan_sites() -> tuple[bool, str]:
    """`glyph_plan` decides nothing (0.1.262).

    For one change of every kind: each plan entry is a site of its `source`
    query's answer and of each query under `also`, asked again here with the
    arguments the plan names; and every site those sources return is an entry.
    Then the two things the acceptance names: the absorbing match comes first
    in a variant change, and under `remove` every reference is WILL_FAIL.

    The plan is asked with `verbose: true`, the full form whose entries carry
    their ranges and every source; the default answer is a projection of it
    the suite holds equal entry by entry.
    """
    told = []
    for project, args in PLAN_CASES:
        a = call(project, "glyph_plan", {**args, "verbose": True})
        if "error" in a:
            return False, f"{args['change']}: refused: {a['error'][:160]}"
        by_source, union = {}, set()
        for s in a.get("sources") or []:
            answer = call(project, f"glyph_{s['query']}", s["arguments"])
            if "error" in answer:
                return False, f"{args['change']}: its source {s['query']} refused: {answer['error'][:120]}"
            sites = plan_source_sites(s["query"], answer)
            by_source[json.dumps(s, sort_keys=True)] = sites
            union |= sites
        entries = a.get("plan") or []
        listed = [plan_key(e) for e in entries]
        if len(set(listed)) != len(listed):
            return False, f"{args['change']}: a site is listed twice"
        for e in entries:
            for label in [e["source"]] + (e.get("also") or []):
                if plan_key(e) not in by_source.get(json.dumps(label, sort_keys=True), set()):
                    return False, f"{args['change']}: {e['path']}:{e['range']['start']['line'] + 1} has no site in {label['query']}"
        missing = union - set(listed)
        if missing:
            return False, f"{args['change']}: source sites missing from the plan: {sorted(missing)[:3]}"
        told.append(f"{args['change']} {len(entries)}")
        if args["change"] == "add_variant":
            if not entries or entries[0].get("consequence") != "ABSORBS":
                return False, "add_variant: the absorbing match is not first"
        if args["change"] == "remove":
            rest = [e for e in entries if e.get("group") != "declaration"]
            if not rest or any(e.get("consequence") != "WILL_FAIL" for e in rest):
                return False, "remove: a reference is not WILL_FAIL"
        if args["change"] == "add_member":
            impls = [e for e in entries if e.get("group") == "implementation"]
            if len(impls) != 5:
                return False, f"add_member: {len(impls)} implementations, the fixture holds five"
    return True, "every entry sourced, every source site listed: " + ", ".join(told)


REFACTOR_SITES = CORPUS / "refactor-sites"

SIGNATURE_SITES = CORPUS / "signature-sites"

# One refactor per kind, on the fixture its acceptance names.
REFACTOR_CASES = [
    (REFACTOR_SITES, {"kind": "rename", "entity": "pay::total_due", "new_name": "amount_owed"}),
    (REFACTOR_SITES, {"kind": "rename", "entity": "pay::Pending", "new_name": "Waiting"}),
    (REFACTOR_SITES, {"kind": "rename", "entity": "pay::Receipt.amount", "new_name": "total"}),
    (REFACTOR_SITES, {"kind": "add_variant", "entity": "pay::Payment", "variant": "Refunded", "payload": "Receipt"}),
    (IMPLEMENTATION_SITES, {"kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "fn(string) -> bool"}),
    (IMPLEMENTATION_SITES, {"kind": "add_member", "entity": "pay::PaymentProcessor", "field": "refund", "type": "bool", "optional": True}),
    (SIGNATURE_SITES, {"kind": "change_signature", "entity": "calc::total", "add_param": "factor:int", "at": 3}),
    (SIGNATURE_SITES, {"kind": "change_signature", "entity": "calc::scale", "remove_param": 2}),
]

# The `glyph refactor` flag for each argument, and whether it takes a value.
REFACTOR_FLAGS = {
    "new_name": True, "variant": True, "payload": True, "field": True, "type": True,
    "optional": False, "add_param": True, "at": True, "remove_param": True,
}


def case_refactor_plan() -> tuple[bool, str]:
    """`glyph_refactor` writes the plan and nothing else (0.1.263).

    For each kind (0.1.264 adds `add_member` and `change_signature`): every
    edit with a `plan_entry` fulfils an entry of `glyph_plan` for the same
    change, named by the entry's own path and range, starts where that entry
    starts, and every entry has exactly one edit; an edit beyond the plan is
    an import line with a reason. Then the patch is written with `glyph
    refactor` in a copy of the fixture, and `glyph_verify` on the written
    files must answer exactly the `verify` the tool computed in memory before
    anything was written.
    """
    told = []
    for root, args in REFACTOR_CASES:
        label = f"{args['kind']} {args['entity']}" + (" optional" if args.get("optional") else "")
        a = call(root, "glyph_refactor", args)
        if "error" in a:
            return False, f"{label}: refused: {a['error'][:160]}"
        if not a.get("summary", {}).get("applies"):
            return False, f"{label}: the patch does not apply: {a.get('refused')}"
        # The refactor ran the verbose plan, and its arguments say so.
        if a["plan"]["arguments"].get("verbose") is not True:
            return False, f"{label}: the refactor did not read the verbose plan"
        plan = call(root, "glyph_plan", a["plan"]["arguments"])
        if "error" in plan:
            return False, f"{label}: the plan refused: {plan['error'][:120]}"
        entries = [plan_key(e) for e in plan.get("plan") or []]
        edits = a.get("edits") or []
        written = [plan_key(e["plan_entry"]) for e in edits if e.get("plan_entry") is not None]
        if sorted(written) != sorted(entries):
            return False, f"{label}: the edits are not the plan's entries"
        for e in edits:
            entry = e.get("plan_entry")
            if entry is not None and (e["path"] != entry["path"] or e["range"]["start"] != entry["range"]["start"]):
                return False, f"{label}: an edit at {e['path']} does not start at the entry it fulfils"
        extra = [e for e in edits if e.get("plan_entry") is None]
        for e in extra:
            if not e.get("reason") or not e.get("old", "").startswith("import "):
                return False, f"{label}: an edit beyond the plan that is not a named import line: {e.get('path')}"
        with tempfile.TemporaryDirectory() as tmp:
            copy = pathlib.Path(tmp) / root.name
            shutil.copytree(root, copy)
            flags = ["refactor", args["kind"], "--entity", args["entity"]]
            for key, takes in REFACTOR_FLAGS.items():
                if key in args:
                    flags += ["--" + key.replace("_", "-")] + ([str(args[key])] if takes else [])
            done = subprocess.run([str(BIN), *flags], capture_output=True, text=True, cwd=copy, timeout=120)
            if done.returncode != 0:
                return False, f"{label}: glyph refactor exited {done.returncode}: {done.stderr[:160]}"
            paths = [f["path"] for f in a.get("files") or []]
            after = call(copy, "glyph_verify", {"paths": paths})
            if after != a.get("verify"):
                return False, f"{label}: the verify in memory is not the verify after writing"
        told.append(f"{args['kind']} {len(entries)}+{len(extra)}")
    return True, "edits == plan (plus named imports), verify in memory == verify after writing: " + ", ".join(told)


HARD = [
    ("missing identity", case_missing_identity),
    ("ambiguous identity", case_ambiguous_identity),
    ("unsupported entity (field)", case_unsupported_entity_field),
    ("malformed module", case_malformed_module),
    ("unresolved import (impact surface)", case_unresolved_import),
    ("unresolved import (compiler)", case_unresolved_import_compiles),
    ("unsupported entity (record)", case_unsupported_entity_record),
    ("variants named or unread", case_variants_are_named_or_explicitly_unread),
    ("a symbol under an unkeyable identity", case_symbol_refuses_an_unkeyable_identity),
    ("a symbol's absent is never omission", case_symbol_absent_is_never_omission),
    ("a prelude identity keys, an unkeyable one does not",
     case_symbol_keys_a_prelude_identity_and_still_refuses_an_unkeyable_one),
    ("missing identity (as a change)", case_missing_identity_change),
    ("references under either import spelling", case_import_spelling),
    ("a match arm under any spelling is a site", case_pattern_spelling),
    ("a component element under any import spelling", case_element_spelling),
    ("its dependencies and impact under any spelling", case_element_spelling_dependencies_and_impact),
    ("definition and hover under any spelling", case_member_spelling_definition_and_hover),
    ("a call under any import spelling", case_call_spelling),
    ("an element is decided as the call it lowers to", case_element_verdicts),
    ("a record against a declared record, both tools", case_record_against_declared_record),
    ("a record cell is held to its edit", case_record_cell_held_to_the_edit),
    ("CALLS is the applied sites, with coverage", case_calls_relation),
    ("REFERENCES is everything else, with coverage", case_references_relation),
    ("provenance: proved vs asserted", case_provenance_is_proved_or_asserted),
    ("a record field is an entity, with its limits", case_field_entity),
    ("a read after map_err is keyed to its record", case_mapped_field_reads),
    ("origin is a node attribute, not a key", case_origin_is_a_node_attribute),
    ("an opaque-ts node gets no inside verdict", case_opaque_node_gets_no_inside_verdict),
    ("GENERATED_FROM is read from a record", case_generated_from_is_answered_from_a_record),
    ("the record is byte-identical across runs", case_the_generation_record_is_byte_identical),
    ("a total states what it could not count", case_summary_states_what_it_could_not_count),
    ("one relation vocabulary, named the same way", case_one_relation_vocabulary),
    ("WILL_FAIL is proved, not assumed", case_verdict_will_fail),
    ("ABSORBS is its own answer", case_verdict_absorbs),
    ("SAFE is proved, not a default", case_verdict_safe),
    ("UNDETERMINED is reached and rare", case_verdict_undetermined),
    ("NOT_INDEXED is a class, not a shrug", case_verdict_not_indexed),
    ("a hop-2 request is answered", case_impact_answers_a_second_hop),
    ("an unparsed call site is unindexed, not judged", case_signature_type_unparsed_site_is_unindexed),
    ("a consequence needs a named change", case_a_change_is_required_for_a_consequence),
    ("assignability: no rule is not compatible", case_assignable_has_no_rule_and_says_so),
    ("a primitive and an interface, both tools", case_interface_against_primitive_both_tools),
    ("assignability: a bigint is not a number", case_bigint_is_not_a_number),
    ("a generic interface application, both tools", case_generic_interface_application_both_tools),
    ("a sibling's interface, both spellings", case_imported_interface_both_spellings),
    ("a second name for an interface", case_second_name_for_an_interface),
    ("assignability: an opaque body is undetermined", case_an_opaque_body_is_undetermined),
    ("an interface value in either spelling", case_interface_value_either_spelling),
    ("an edge out of a declaration is exact or unclaimed", case_dependencies_out_of_an_unreadable_module),
    ("an export surface is never [] by accident", case_exports_are_never_an_empty_list_by_accident),
    ("a call in an @example is a site", case_a_site_in_an_example_is_a_site),
    ("a caller through a field is absent and named", case_a_caller_through_a_field_is_absent_and_named),
    ("a function value is decided at its slot", case_a_function_value_is_decided_at_its_slot),
    ("an uncompared slot is undecided and named", case_an_uncompared_slot_is_undecided_and_named),
    ("a method match compiles", case_a_method_match_compiles),
    ("every method is listed, excluded or counted", case_every_method_is_listed_excluded_or_counted),
    ("an opaque stdlib type against a primitive", case_an_opaque_stdlib_type_against_a_primitive),
    ("a record against a literal-keyed map, both ways", case_record_against_literal_map_both_ways),
    ("assignable and check agree on the map table", case_record_map_assignable_agrees_with_check),
    ("a map key left to tsc says why", case_left_to_tsc_map_key_names_why),
    ("from_optional has no signature and says why", case_from_optional_publishes_no_signature_and_is_not_searched),
    ("a read that may be absent never hovers bare", case_a_read_that_may_be_absent_never_hovers_bare),
    ("check, --agent and fix agree on E0235", case_e0235_check_agent_and_fix_agree),
    ("a literal-keyed map read hovers as its value", case_a_literal_key_read_hovers_as_its_value),
    ("a literal with a spread hovers as its merge", case_a_spread_literal_hovers_as_its_merge),
    ("one declaration has one identity", case_one_declaration_has_one_identity),
    ("an accepted `??` hovers as its type", case_an_accepted_coalesce_hovers_as_its_type),
    ("check and --agent agree on a `??` default", case_e0204_at_a_coalesce_default_check_and_agent_agree),
    ("E0268's alternative is the removal fix writes", case_e0268_alternatives_are_the_removal_fix_writes),
    ("an example diagnostic sits in its annotation", case_example_diagnostics_sit_in_the_annotation),
    ("E0270 exactly where assignable fails both ways", case_eq_overlap_is_assignable_both_ways),
    ("a constructor value hovers tsc's type", case_constructor_types),
    ("an alias and its written type, one answer", case_alias_spelling_is_one_answer),
    ("E0272 exactly where operands differ in kind", case_order_operands_are_one_kind),
    ("a second name's variants are the union's", case_variants_through_alias),
    ("a match through a second name is the written match", case_match_through_alias_is_the_written_match),
    ("implementation-sites: listed iff held", case_implementation_sites),
    ("plan-sites: every entry sourced, every site listed", case_plan_sites),
    ("refactor-plan: edits are the plan, verify is a write", case_refactor_plan),
]

KNOWN: list[tuple[str, object, str]] = []


def main() -> int:
    if not BIN.exists():
        print(f"missing {BIN}; run cargo build --release first")
        return 1

    failures, promoted = [], []
    for label, fn in HARD:
        ok, why = fn()
        print(f"{'PASS' if ok else 'FAIL'}  {label:36} {why}")
        if not ok:
            failures.append((label, why))

    for label, fn, gap in KNOWN:
        ok, why = fn()
        if ok:
            print(f"FIXED {label:36} {why}  ({gap})")
            promoted.append((label, gap))
        else:
            print(f"KNOWN {label:36} {why}  ({gap})")

    print()
    if failures:
        print(f"{len(failures)} of {len(HARD)} invariant checks failed:")
        for label, why in failures:
            print(f"  {label}: {why}")
        print()
        print("An impact answer that manufactures a relation is worse than no impact")
        print("answer, because the caller edits believing it has seen the surface.")
        return 1

    if promoted:
        print("A known-failing case now passes. Promote it to a hard assertion and")
        print("close its entry, in the same change that fixed it:")
        for label, gap in promoted:
            print(f"  {label} ({gap})")
        return 1

    known = f", {len(KNOWN)} known gaps unchanged" if KNOWN else ""
    print(f"exact-or-absent OK: {len(HARD)} invariants hold{known}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
