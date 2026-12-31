# Website roadmap

The site at glyphlang.io has its own lifecycle, separate from the compiler's.
The compiler ships numbered releases to npm (see [releases.md](releases.md));
the site ships whenever a pull request merges to `main`, because the Pages
workflow deploys `web/` on every push. A site change needs no compiler release,
and a compiler release changes the site only where a generated number or a
version string moves.

## How the site is built and checked

- **Source of truth:** `site/` (pages, partials, styles, translations,
  release notes). `scripts/build_site.py` renders it into `web/`, which is
  committed. Nothing under `web/` is edited by hand.
- **Generated content:** the `/catches/` page, each TypeScript case's own
  page under it, and every count of checked cases come from `catches/`;
  release notes come from `site/releases/0.1.N.html`; sitemap dates come from
  content hashes in `site/lastmod.json`.
- **Gates on every pull request:** `check_site_built.py` (web/ matches the
  source), `check_site.py` (links, HTML, sub-nav, sitemap, JSON-LD, balanced
  CSS), `check_i18n.py` (translation structure, code identity, wording),
  `check_releases.py`, `check_docs_compile.py` (every code sample compiles),
  `check_scaffold_docs.py` and `check_catches.py`.
- **Languages:** English is the source. Brazilian Portuguese, Spanish,
  Japanese, Turkish, Simplified Chinese, Korean, German, Russian and Thai are
  translated page by page through segment files (`site/i18n/README.md`). When
  the English changes, the translation is reported stale and the page says so
  until the changed segments are redone. Release notes stay English.

## Writing a release page

Every release has its own page at `/releases/0.1.N/`, written in
`site/releases/0.1.N.html` and rendered by `scripts/build_site.py`. The format
is specified in the docstring of `scripts/site_versions.py`, and
`scripts/check_releases.py` enforces it. In short:

- **Front matter.** `version`, `month`, `date` and `tags` as before, plus
  `headline` (the one line the lists and the feed show), `title` (the page's
  `<title>` stem and `<h1>`, 45 to 60 characters, leading with what a
  developer would search for; the build appends ` · Glyph 0.1.N`),
  `description` (the meta description and the month listing's summary, 120 to
  155 characters) and an optional `related` list of site paths.
- **Body.** Exactly five `<h2>` sections, in this order and spelled exactly:
  `<h2 id="what">What changed</h2>`, `<h2 id="why">Why</h2>`,
  `<h2 id="decisions">Decisions</h2>`,
  `<h2 id="for-you">What it means for you</h2>` and
  `<h2 id="upgrading">Upgrading</h2>`. Nothing before the first; no section
  empty; at least 250 words of prose outside `<pre>` blocks.
- **Reader.** A TypeScript developer who arrived from a search and has never
  heard of Glyph: the first paragraph says what Glyph is in one sentence.
  Decisions cite D-decisions from `docs/language/spec.md` and gap numbers from
  `docs/dogfooding-gaps.md`. Upgrading says whether the release is Breaking
  and how that was measured, and what to change. Breaking means the release
  refuses a program the previous version accepted, or changes what an
  accepted program does; the second half applies from 0.1.300 on (changed
  2026-12-31), and earlier pages stay as written. A small release says it is
  small instead of padding.
- **Facts.** Only from the release's sources: its `releases.md` entry, its
  commits, the gap entries it closed and the spec. A code example is either
  carried over from checked notes or run on that exact version with `npx -y
  @glyphlang/glyph@0.1.N`, its output pasted as printed. The newest release's
  code blocks are compiled by `check_docs_compile.py`.
- **Contributors.** A release that carries an outside contribution names the
  contributor in What changed, with their GitHub login linked to their
  profile and a link to the merged pull request. Run
  `python3 scripts/update_contributors.py` before `python3 scripts/build_site.py`
  at each release, so `/contributors/` lists the same people. A first-time
  contributor also needs a note in `site/contributor-notes.json`, one or two
  sentences on what their work changed; the build stops until it is written.

The page itself adds a "Try it" block with the `npx` and pinned `npm install`
commands for that version, a Related block, the previous and next release, a
TechArticle and a breadcrumb in its structured data, and a sitemap entry.
`/releases/` lists every release; the `/versions/` month pages list each
release's headline and summary under the anchor its notes used to have, and
link to its page.

`check_releases.py` holds every release to the format, so a release cannot
ship without a full page.

## Shipped

**2026-11-19 · The redesign** (PR #177). The site moved to a generator with one
design system in light and dark; journey pages for TypeScript engineers, teams,
agent builders, skeptics and language designers; `/catches/` generated from
checked cases; a journeys menu; monthly release notes with a feed; the home
page in nine languages. Every existing URL was kept.

**2026-11-19 · Fixes and corrections** (PRs #178, #179, #180, #190). Layout
audit fixes (aligned edges, no sideways scroll, one heading scale); the phone
menu after scrolling; two corrected claims about what `tsc` lets through;
distinct icons on the agents page.

**2026-11-19 · Phone, SEO, highlighting, content** (PRs #181, #191, #192,
#193). Tap targets and wrapping output on phones, one content width; link
previews, generated sitemap dates, structured data, self-hosted fonts, a 404
page, dated release notes, Markdown copies for agents; build-time syntax
highlighting for every code block; one generated count of checked cases, plainer
copy, an `npx`-first install, and a comparison with ReScript, Gleam and Elm.

**2026-11-20 · Every page in ten languages** (PRs #194, #196). A CSS hotfix
for desktop styles; all 48 non-release pages translated into nine languages;
the site check now fails on unbalanced CSS braces.

**2026-11-20 · "Where to go from here" as an index.** The six tinted tiles on
the home page became a numbered list with hairline rules, the whole row as the
link, and trying it moved to a dark strip with two buttons. Same text, so every
translation carried over unchanged.

**2026-11-20 · A payment example on the start page; "cases", not
"mistakes".** The first-program walkthrough breaks a payment `match` by adding
`Refunded`, the way an agent would, instead of deleting an arm, and the fix no
longer suggests an `else`. The checked TypeScript examples are called "cases"
everywhere they are counted.

**2026-11-20 · The new playground** (PR #200). Two columns, the editor on the
left and the result on the right; a TypeScript tab that shows each case's
recorded result; a live "Your edit" diff against the example you started from.

**2026-11-21 · "Your agent can ask the compiler first"; generated release
counts.** The home page's `csvql` section became an agent's exchange with the
MCP server: `glyph_impact` on adding `Date` to the `Value` union, the ten
sites it names (eight `WILL_FAIL`, two `ABSORBS`), the change that turns a
catch-all into named arms, and the passing `glyph check`, all quoted from a run
against 0.1.152 and translated into the nine languages. `/teams/` now
generates its count of the newest month's releases and the dates it covers from
the release notes (`{{releases:month-count}}`, `{{releases:month-start}}`,
`{{releases:latest-date}}`) instead of writing them by hand.

**2026-11-21 · One pillar order everywhere.** The site's pillar menu, the pillar pages' numbering and previous/next links, the `/design/` cards and the README now follow the manifesto's order: verifiability, greppability, abstraction, diff stability.

**2026-11-21 · One page per catch.** Each of the 37 TypeScript cases has its
own page at `/catches/<slug>/`, generated by `scripts/site_catches.py` from the
case files, in English and the nine languages: the TypeScript and what it did,
the Glyph and what the compiler said with its error code, what a fully
configured TypeScript project catches, and previous/next in the ranked order.
Each is in the sitemap with a content-hashed date and carries a breadcrumb and
a TechArticle. Cards on `/catches/` link to their pages, and so do the home
hero, the home page's top cases and the refused table on `/hardening/`, which
linked to `/catches/#<slug>` before. Traps and holes have no page yet: they
carry only a one-line summary.

**2026-11-21 · The scannable answer format everywhere.** Every answer and the
four pillar pages follow the format piloted on `/answers/verifiability/` and
`/answers/typed-apis/`: the short answer, one visual under it, an "On this
page" list on the longer pages, sections that are a heading, a sentence or two
and one artifact, longer explanation and history in collapsed rows, and "Where
it stands" as one-line items. The sentences, code blocks and section anchors
are the ones the pages had. The translations in the nine languages follow the
new structure, including the answers that were behind their English
(`codegen`, `parse-errors`, `typed-apis`, `early-errors`).

**2026-11-22 · A React component on `/from-typescript/`; what Breaking means
on `/teams/`.** `/from-typescript/` now shows, right after the four deltas, an
invite list written in TSX and in Glyph side by side: an empty state, a count
line and a label per row, with `&&` and `? :` on the TSX side and `<if>` and
`<match>` elements on the Glyph side. The page's "there is no if" now says
that holds for statements and expressions, and that JSX has `<if>`. The Glyph half is compiled by `check_docs_compile.py` against
React 18. A line under it points at `/answers/tooling/` and
`/answers/debugging/` and says what `glyph build --watch` does with a Vite dev
server, as measured on 0.1.166: a rebuild on every save of a `.glyph` file, a
full page reload rather than a hot swap, and no reload at all when the output
sits in Vite's `dist/`; `/answers/embedding/`, which still said there was no
watch mode, now says the same. `/teams/` has a short section on what a Breaking release
usually means (the compiler refusing a program that was already wrong, with
0.1.159 and 0.1.162 as examples and 0.1.160 as the counterexample), that a
release reaches a project only when its pin moves, and that the emitted
TypeScript stays usable. Both in the nine languages.

**2026-12-16 · A page for every release.** Each release renders at
`/releases/0.1.N/` with its own title, description, structured data and
sitemap entry, `/releases/` lists them all with a breaking-only filter, and
the nav's Versions link became Releases. The `/versions/` month pages now
carry a headline and summary per release, linking to its page, so the notes
appear on one page only. All 229 release files are rewritten into the
release-page format from each release's own sources, and `check_releases.py`
holds every one of them to it.

## Next

1. **Launch readiness.** An FAQ that answers why the compiler is written in
   Rust and how Glyph was built; the README opening on a TypeScript-passes /
   Glyph-refuses pair; a 60 to 90 second demo. Done on 2026-11-21: an "Open
   in playground" link on each case the playground carries (21 of the 37
   TypeScript cases and the 5 traps), on `/catches/` and on each case's page.
2. **Search data.** The sitemap submitted to Search Console, indexing of all
   pages and languages checked, and the search queries that bring people in,
   read through seo-monster once its Google sign-in is set up.
3. **Translation polish.** Shorten translated descriptions that run past search
   result length; one number format policy across languages; remove the unused
   `Reference` menu key.
4. **Launch.** Show HN, then r/typescript and the other channels in the launch
   plan, posted by the author. Target: the week of 8 December 2026, or mid
   January.
