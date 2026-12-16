"""The site's release notes: one page per release, the /releases/ index,
the /versions/ month listings, and the feed.

Each release's notes live in their own file, site/releases/<version>.html.
This docstring is the format; docs/roadmap/website.md ("Writing a release
page") points here.

    ---
    version: 0.1.230
    month: 2026-12
    date: 2026-12-16
    tags: breaking
    headline: Generic calls bind the type tsc binds
    title: Generic type parameter inference that matches tsc
    description: Glyph 0.1.230 infers a generic call's type parameters the way
    related: /from-typescript/, /answers/verifiability/, /answers/upgrades/
    ---
    <h2 id="what">What changed</h2>
    <p>...</p>
    <h2 id="why">Why</h2>
    <p>...</p>
    <h2 id="decisions">Decisions</h2>
    <p>...</p>
    <h2 id="for-you">What it means for you</h2>
    <p>...</p>
    <h2 id="upgrading">Upgrading</h2>
    <p>...</p>

(`description` is one line in the file; it is cut short above to fit.)

Front matter, one `key: value` per line:

  version      required. X.Y.Z, and the file name is <version>.html.
  month        required. YYYY-MM, the month it shipped.
  date         the day it shipped, YYYY-MM-DD inside `month`: the day its tag
               was pushed, which is what publishes it (`git for-each-ref
               --format='%(creatordate:short)' refs/tags/v0.1.N`). The pages
               show it in a <time> element, the feed dates the entry with it,
               and it is the page's datePublished. Without it, the first of
               the month stands in.
  tags         a comma list of `breaking` (the release rejects a program the
               previous one accepted, established by running both) and
               `shipped`.
  headline     one sentence saying what the release is for. It is the line
               the /releases/ index, the month listings, the /versions/ hub
               and the feed show. Without it, the notes' leading <h3> or the
               first sentence of their first paragraph stands in.
  title        the stem of the release page's <title> and its <h1>, written
               for search: lead with what a developer would type into a
               search box (the feature or the error, not the version), 45 to
               60 characters as plain text. The build appends
               " · Glyph <version>", so the full <title> reads
               "Generic type parameter inference that matches tsc · Glyph
               0.1.230"; do not write the version at the end yourself.
               Plain text: no tags, and &quot; for a double quote.
  description  the meta description, and the summary under the headline on
               the month listing: 120 to 155 characters as plain text, one or
               two sentences that would make someone click. Plain text, as
               for `title`.
  related      optional. A comma list of site paths ("/answers/upgrades/",
               "/diary/<slug>/", "/releases/0.1.229/"), each a page the site
               renders. Each becomes a link, with that page's title, in the
               page's Related block. Docs on GitHub are linked inline in the
               body instead.

The body is HTML in exactly five sections, each opened by an <h2> written
exactly as below, in this order, with nothing before the first one:

  <h2 id="what">What changed</h2>
  <h2 id="why">Why</h2>
  <h2 id="decisions">Decisions</h2>
  <h2 id="for-you">What it means for you</h2>
  <h2 id="upgrading">Upgrading</h2>

Inside a section: paragraphs, <h3> subheads, lists, <pre> code. No other
<h2>. Every section holds text. "What changed" says, in its first
paragraph, what Glyph is in one sentence, for a TypeScript developer who
arrived from a search and has never heard of it. "Decisions" cites the
D-decisions in docs/language/spec.md and the gap numbers in
docs/dogfooding-gaps.md that the release made or closed, and says what was
turned down where the sources say. "Upgrading" says whether the release is
Breaking and how that was established, and what to change in your code if
anything. The prose outside <pre> blocks is at least MIN_WORDS words; a
small release says plainly that it is small rather than padding. A code
example is either carried over verbatim from notes that were checked when
written, or run on that exact version (npx -y @glyphlang/glyph@<version>)
with the real output pasted.

The page adds, after the five sections and not in the file, a "Try it"
block (`npx -y @glyphlang/glyph@<version> --version` and `npm install -D
--save-exact @glyphlang/glyph@<version>`) and a Related block (the
`related` pages, the release's month on /versions/, the /releases/ index),
then links to the previous and next release.

scripts/check_releases.py holds a release to this format when it is
FORMAT_FROM or later, is listed in CONVERTED, or sets `title` or
`description` (Release.in_format). The others, written before the format,
are legacy and render with fallbacks: their headline as the title, a
description built from the headline and the opening of the notes, and the
notes under a single "What changed" heading. Writing the notes for a release
is: add site/releases/0.1.N.html in this format, then run
`python3 scripts/build_site.py`. check_releases.py also fails when a version
up to the one in glyph-compiler/Cargo.toml has no file, so a release cannot
go out without notes. Nobody sets `Latest`: it goes on the highest version.

What scripts/build_site.py gets from this module:

  /releases/<version>/   one page per release (release_pages()), from
                         site/pages/releases/index.html's front matter for
                         nothing but the index; each release page is English
                         only (no hreflang alternates), self-canonical, in
                         sitemap-en.xml, and dated by the site's content hash
                         like any other page. Its JSON-LD is a TechArticle
                         (datePublished from `date`, dateModified from the
                         hash) and a BreadcrumbList Home > Releases > version.
  /releases/             every release, newest first, grouped by month, with
                         a breaking-only filter. Its placeholders:
                           {{relpages:index}}   the list
                           {{relpages:script}}  the filter
  /versions/YYYY-MM/     each month's releases (pages()), one entry each: the
                         version, the tags, the date, the headline and the
                         description, linking to the release's page. Each
                         entry keeps the anchor id="<version>", so an old link
                         such as /versions/2026-11/#0.1.149 still lands on it,
                         and the notes live only on the release's own page.
  /versions/             the hub: the month index and the newest HUB_SIZE
                         releases, linking to their pages.
  /versions/feed.xml     an Atom feed of the newest releases. Each entry links
                         to the release's page; its <id> stays the month
                         anchor it was first published under, so a feed
                         reader does not show old entries as new.

The month page's placeholders, in site/pages/versions/index.html:

  {{versions:months}}    the month selector and the breaking-only toggle; on
                         /versions/, the month index and the list's heading
  {{versions:releases}}  this page's releases, newest first; on /versions/,
                         the newest HUB_SIZE as one line each
  {{versions:pager}}     links to the next newer and older month (empty on
                         /versions/)
  {{versions:script}}    the toggle and old-anchor script

Any other page may quote the notes with `{{releases:...}}`, which
build_site.py expands through expand_quotes():

  {{releases:count}}          how many releases have notes
  {{releases:breaking}}       how many are marked Breaking
  {{releases:latest}}         the newest version
  {{releases:month-count}}    how many releases shipped in the newest
                              release's month
  {{releases:month-start}}    the first day of that month, as a date in the
                              page's language
  {{releases:latest-date}}    the day the newest release shipped, likewise
  {{releases:breaking-cost}}  the newest Breaking releases, each with the
                              sentence its own note gives about the example
                              apps, quoted as written

The anchor id is the version exactly as people write it; ids may contain
dots and start with a digit in HTML, and nothing selects a release by id in
CSS (the script uses getElementById and the CSS uses :target), so there is
nothing to escape.

Python standard library only.
"""
from __future__ import annotations

import html
import json
import pathlib
import re
from dataclasses import dataclass

import site_i18n

ROOT = pathlib.Path(__file__).resolve().parent.parent
RELEASES = ROOT / "site" / "releases"
ORIGIN = "https://glyphlang.io"

# Versions that were never released with notes: 0.1.1 was never published,
# and 0.1.33 was skipped. scripts/check_releases.py allows these two only.
KNOWN_GAPS = {"0.1.1", "0.1.33"}

KEYS = {"version", "month", "date", "tags", "headline", "title", "description", "related"}
TAGS = {"breaking", "shipped"}
FEED_SIZE = 30
HUB_SIZE = 20     # how many of the newest releases /versions/ lists

# The release page's format (see the module docstring), as
# scripts/check_releases.py enforces it.
SECTIONS = [("what", "What changed"), ("why", "Why"), ("decisions", "Decisions"),
            ("for-you", "What it means for you"), ("upgrading", "Upgrading")]
TITLE_LEN = (45, 60)          # plain-text characters of `title`
DESCRIPTION_LEN = (120, 155)  # plain-text characters of `description`
MIN_WORDS = 250               # prose words in the body, outside <pre>

# The cutover. Every release from FORMAT_FROM on is held to the format, and so
# is every release in CONVERTED and every file that sets `title` or
# `description`. The others are LEGACY: written before the format, rendered
# with fallbacks, and rewritten one by one. Converting one means rewriting its
# file and adding its version to CONVERTED; check_releases.py says so when a
# file is in the format and not listed. When LEGACY is empty, delete
# FORMAT_FROM, CONVERTED and in_format() and hold every release to the format.
FORMAT_FROM = "0.1.230"
CONVERTED = {"0.1.23", "0.1.211"}

MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July",
               "August", "September", "October", "November", "December"]


class VersionsError(Exception):
    pass


@dataclass
class Release:
    version: str
    month: str          # YYYY-MM
    date: str | None    # YYYY-MM-DD, the day it shipped
    tags: list[str]
    headline: str       # HTML
    headline_from: str  # "front matter" | "h3" | "sentence"
    body: str           # the notes' inner HTML, byte for byte as written
    path: pathlib.Path
    title: str | None = None        # the page title's stem, HTML
    description: str | None = None  # the meta description, HTML
    related: tuple[str, ...] = ()   # site paths

    @property
    def key(self) -> tuple[int, ...]:
        return vkey(self.version)

    @property
    def breaking(self) -> bool:
        return "breaking" in self.tags

    @property
    def permalink(self) -> str:
        """The release's own page."""
        return f"/releases/{self.version}/"

    @property
    def month_anchor(self) -> str:
        """Where the release lived before it had a page, and where its entry
        on the month listing still is."""
        return f"/versions/{self.month}/#{self.version}"

    @property
    def in_format(self) -> bool:
        return (self.key >= vkey(FORMAT_FROM) or self.version in CONVERTED
                or self.title is not None or self.description is not None)

    @property
    def stem(self) -> str:
        """The page's <h1> and the start of its <title>, HTML."""
        return self.title if self.title else self.headline

    @property
    def page_title(self) -> str:
        return f"{self.stem} · Glyph {self.version}"

    @property
    def summary(self) -> str:
        """The meta description: `description`, or for a legacy release one
        built from the headline and the opening of the notes."""
        return self.description if self.description else fallback_description(self)

    @property
    def day(self) -> str:
        """The ship date, or the first of the month for a release without one."""
        return self.date or f"{self.month}-01"


def vkey(v: str) -> tuple[int, ...]:
    return tuple(int(x) for x in v.split("."))


def month_name(month: str, short: bool = False) -> str:
    year, m = month.split("-")
    name = MONTH_NAMES[int(m) - 1]
    return f"{name[:3] if short else name} {year}"


# ---------------------------------------------------------------- data


def parse(path: pathlib.Path) -> Release:
    where = path.relative_to(ROOT).as_posix()
    text = path.read_text()
    if not text.startswith("---\n"):
        raise VersionsError(f"{where}: no front matter (the file must start with '---')")
    try:
        header, body = text[4:].split("\n---\n", 1)
    except ValueError:
        raise VersionsError(f"{where}: front matter is not closed with '---'") from None
    fm: dict[str, str] = {}
    for n, line in enumerate(header.split("\n"), start=2):
        if not line.strip():
            continue
        m = re.match(r"([a-z]+): (.+)$", line)
        if not m or m.group(1) not in KEYS:
            raise VersionsError(f"{where}: line {n} is not one of {sorted(KEYS)} as 'key: value': {line!r}")
        if m.group(1) in fm:
            raise VersionsError(f"{where}: {m.group(1)!r} given twice")
        fm[m.group(1)] = m.group(2).strip()
    for key in ("version", "month"):
        if key not in fm:
            raise VersionsError(f"{where}: front matter needs {key!r}")
    version = fm["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise VersionsError(f"{where}: version {version!r} is not X.Y.Z")
    if path.name != f"{version}.html":
        raise VersionsError(f"{where}: says version {version}, so the file must be site/releases/{version}.html")
    month = fm["month"]
    if not re.fullmatch(r"\d{4}-(0[1-9]|1[0-2])", month):
        raise VersionsError(f"{where}: month {month!r} is not YYYY-MM")
    date = fm.get("date")
    if date is not None:
        if not re.fullmatch(r"\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])", date):
            raise VersionsError(f"{where}: date {date!r} is not YYYY-MM-DD")
        if not date.startswith(month + "-"):
            raise VersionsError(f"{where}: date {date} is not in month {month}")
    tags = [t.strip() for t in fm.get("tags", "").split(",") if t.strip()]
    for t in tags:
        if t not in TAGS:
            raise VersionsError(f"{where}: unknown tag {t!r} (one of {sorted(TAGS)})")
    if body.endswith("\n"):
        body = body[:-1]
    if not body.strip():
        raise VersionsError(f"{where}: the notes are empty")
    if "headline" in fm:
        headline, source = fm["headline"], "front matter"
    else:
        headline, source = derive_headline(body, where)
    related = tuple(x.strip() for x in fm.get("related", "").split(",") if x.strip())
    for href in related:
        if not re.fullmatch(r"/(?:[a-z0-9.-]+/)*", href):
            raise VersionsError(f"{where}: related entry {href!r} is not a site path like /answers/upgrades/")
    return Release(version, month, date, tags, headline, source, body, path,
                   fm.get("title"), fm.get("description"), related)


def plain(text: str) -> str:
    """HTML (front matter or notes) as plain text, whitespace collapsed."""
    return " ".join(html.unescape(re.sub(r"<[^>]+>", "", text)).split())


def prose_words(body: str) -> int:
    """The words of the notes outside <pre> blocks."""
    return len(plain(re.sub(r"<pre\b.*?</pre>", " ", body, flags=re.S)).split())


def format_problems(r: Release) -> list[str]:
    """What keeps a release file from the format in the module docstring,
    one line per problem; empty when it is in the format."""
    out = []
    for key, (lo, hi) in (("title", TITLE_LEN), ("description", DESCRIPTION_LEN)):
        value = getattr(r, key)
        if value is None:
            out.append(f"no {key!r} in the front matter ({lo} to {hi} characters)")
        elif not lo <= len(plain(value)) <= hi:
            out.append(f"{key!r} is {len(plain(value))} characters; it must be {lo} to {hi}")
    for key in ("title", "description"):
        value = getattr(r, key)
        if value is not None and re.search(r'[<>"]', value):
            out.append(f"{key!r} holds a tag or a raw quote; it is plain text (write &quot; for a quote)")
    if r.title is not None and re.search(r"(?i)glyph\s*\d|\d+\.\d+\.\d+\s*$", plain(r.title)):
        out.append("'title' names the Glyph version; the build appends ' · Glyph <version>' itself")
    if r.headline_from != "front matter":
        out.append("no 'headline' in the front matter")
    heads = list(re.finditer(r"<h2\b[^>]*>.*?</h2>", r.body, re.S))
    want = [f'<h2 id="{i}">{t}</h2>' for i, t in SECTIONS]
    got = [m.group(0) for m in heads]
    if got != want:
        missing = [w for w in want if w not in got]
        extra = [g for g in got if g not in want]
        if missing:
            out.append("missing section heading(s): " + ", ".join(missing))
        if extra:
            out.append("heading(s) that are not one of the five sections: " + ", ".join(extra))
        if not missing and not extra:
            out.append("the five section headings are out of order; they go " +
                       ", ".join(f"#{i}" for i, _ in SECTIONS))
        return out
    if r.body[:heads[0].start()].strip():
        out.append('text before <h2 id="what">: the body starts with the first section')
    for n, (m, (sid, _)) in enumerate(zip(heads, SECTIONS)):
        end = heads[n + 1].start() if n + 1 < len(heads) else len(r.body)
        if not plain(r.body[m.end():end]):
            out.append(f"section #{sid} is empty")
    words = prose_words(r.body)
    if words < MIN_WORDS:
        out.append(f"the notes are {words} words outside <pre> blocks; the minimum is {MIN_WORDS}")
    return out


def fallback_description(r: Release) -> str:
    """A legacy release's meta description, from its headline and the
    opening of its notes, cut at a word to at most DESCRIPTION_LEN[1]."""
    head = plain(r.headline).rstrip(".")
    text = f"Glyph {r.version}: {head}."
    rest = plain(re.sub(r'<pre\b.*?</pre>|<h3\b.*?</h3>|<span class="tag\b[^"]*">.*?</span>', " ",
                        r.body, flags=re.S))
    if rest.startswith(head):
        rest = rest[len(head):].lstrip(" .")
    if rest:
        text += " " + rest
    limit = DESCRIPTION_LEN[1]
    if len(text) > limit:
        text = text[:limit - 1].rsplit(" ", 1)[0].rstrip(",;:") + "…"
    return esc(text)


def derive_headline(body: str, where: str) -> tuple[str, str]:
    """The entry's leading <h3>, or the first sentence of its first <p>."""
    m = re.match(r"\s*<h3>(.*?)</h3>", body, re.S)
    if m:
        return m.group(1).strip(), "h3"
    m = re.search(r"<p>(.*?)</p>", body, re.S)
    if not m:
        raise VersionsError(f"{where}: no headline in the front matter, and the notes "
                            "start with neither an <h3> nor a <p> to take one from")
    return first_sentence(m.group(1)), "sentence"


def first_sentence(para: str) -> str:
    """The HTML up to the first sentence end that is outside any tag or
    element, so a cut never leaves a <code> or <strong> open."""
    depth, i = 0, 0
    while i < len(para):
        c = para[i]
        if c == "<":
            j = para.index(">", i)
            tag = para[i:j + 1]
            if tag.startswith("</"):
                depth -= 1
            elif not tag.endswith("/>") and not re.match(r"<(br|img|wbr)\b", tag):
                depth += 1
            i = j + 1
            continue
        if c in ".!?" and depth == 0:
            nxt = para[i + 1:i + 2]
            prev = para[max(0, i - 4):i]
            if (nxt == "" or nxt.isspace()) and not re.search(r"(\be\.g|\bi\.e|\bvs)$", prev):
                return para[:i + 1].strip()
        i += 1
    return para.strip()


def load() -> list[Release]:
    """Every release, newest first."""
    if not RELEASES.is_dir():
        raise VersionsError(f"{RELEASES.relative_to(ROOT)} is missing")
    out = [parse(p) for p in sorted(RELEASES.glob("*.html"))]
    if not out:
        raise VersionsError("site/releases/ holds no release")
    out.sort(key=lambda r: r.key, reverse=True)
    for newer, older in zip(out, out[1:]):
        if newer.month < older.month:
            raise VersionsError(
                f"{newer.path.relative_to(ROOT)}: {newer.version} is dated {newer.month}, "
                f"before {older.version} ({older.month})")
    return out


def months(releases: list[Release]) -> list[str]:
    """Every month with a release, newest first."""
    return sorted({r.month for r in releases}, reverse=True)


# ---------------------------------------------------------------- markup


def esc(s: str) -> str:
    return html.escape(s, quote=True)


def count_label(n: int, b: int) -> str:
    s = f"{n} release{'s' if n != 1 else ''}"
    return s + (f" · {b} breaking" if b else "")


def months_html(releases: list[Release], current: str, on_index: bool) -> str:
    out = ['      <nav class="month-nav" aria-label="Releases by month">']
    for m in months(releases):
        rs = [r for r in releases if r.month == m]
        b = sum(r.breaking for r in rs)
        attrs = ""
        if m == current:
            attrs = ' class="active" aria-current="true"' if on_index else ' class="active" aria-current="page"'
        out.append(f'        <a href="/versions/{m}/"{attrs}><span class="mn-month">{month_name(m, short=True)}</span>'
                   f' <span class="mn-count">· {count_label(len(rs), b)}</span></a>')
    out.append("      </nav>")
    rs = [r for r in releases if r.month == current]
    b = sum(r.breaking for r in rs)
    out += [
        '      <div class="month-head">',
        f'        <h2 class="month-title">{month_name(current)}</h2>',
        f'        <p class="month-sum">{count_label(len(rs), b).replace(" · ", ", ")}, '
        f"{rs[-1].version} to {rs[0].version}</p>" if len(rs) > 1 else
        f'        <p class="month-sum">{count_label(len(rs), b).replace(" · ", ", ")}, {rs[0].version}</p>',
        '        <label class="breaking-only" hidden><input type="checkbox" /> Breaking only</label>',
        "      </div>",
    ]
    return "\n".join(out) + "\n"


def hub_months_html(releases: list[Release]) -> str:
    """The month index and the heading of /versions/'s list of the newest
    releases. Nothing is active: the hub is not a month."""
    out = ['      <nav class="month-nav" aria-label="Releases by month">']
    for m in months(releases):
        rs = [r for r in releases if r.month == m]
        b = sum(r.breaking for r in rs)
        out.append(f'        <a href="/versions/{m}/"><span class="mn-month">{month_name(m, short=True)}</span>'
                   f' <span class="mn-count">· {count_label(len(rs), b)}</span></a>')
    out.append("      </nav>")
    n = min(HUB_SIZE, len(releases))
    out += [
        '      <div class="month-head">',
        '        <h2 class="month-title">Recent releases</h2>',
        f'        <p class="month-sum">the newest {n} of {len(releases)}; each links to its own page; <a href="/releases/">every release</a> is on one list</p>',
        "      </div>",
    ]
    return "\n".join(out) + "\n"


def hub_html(releases: list[Release]) -> str:
    """The newest releases as one line each, linking to the notes."""
    latest = releases[0].version
    rows = []
    for r in releases[:HUB_SIZE]:
        tags = tags_html(r, latest)
        rows.append(f'        <li class="ri"><a class="ri-ver" href="{r.permalink}">{esc(r.version)}</a>{tags}'
                    f'{date_html(r)}<span class="ri-headline">{r.headline}</span></li>\n')
    return '      <ol class="rel-index">\n' + "".join(rows) + "      </ol>\n"


def tags_html(r: Release, latest: str | None) -> str:
    out = ""
    if r.version == latest:
        out += '<span class="rel-tag latest">Latest</span>'
    if r.breaking:
        out += '<span class="rel-tag breaking">Breaking</span>'
    return out


def release_html(r: Release, latest: str) -> str:
    """A release's entry on its month's listing: the version, its tags and
    date, the headline and the description, linking to the release's page.
    The notes are on that page only."""
    attrs = f' id="{esc(r.version)}"'
    if r.breaking:
        attrs += " data-breaking"
    tags = tags_html(r, latest)
    summary = f'          <p class="rel-sum">{r.description}</p>\n' if r.description else ""
    return (
        f'        <article class="release"{attrs}>\n'
        '          <div class="rel-head">\n'
        f'            <h3 class="rel-ver"><a href="{r.permalink}">{esc(r.version)}</a></h3>\n'
        + (f"            {tags}\n" if tags else "")
        + f'            {date_html(r)}\n'
        "          </div>\n"
        f'          <p class="rel-headline"><a href="{r.permalink}">{r.headline}</a></p>\n'
        + summary
        + f'          <p class="rel-more"><a href="{r.permalink}">What changed in {esc(r.version)} &rarr;</a></p>\n'
        "        </article>\n"
    )


def date_html(r: Release) -> str:
    if r.date:
        y, m, d = r.date.split("-")
        shown = f"{int(d)} {MONTH_NAMES[int(m) - 1][:3]} {y}"
        return f'<time class="rel-date" datetime="{r.date}">{shown}</time>'
    return f'<time class="rel-date" datetime="{r.month}">{month_name(r.month)}</time>'


def month_h1(month: str) -> str:
    return f"<h1>{month_name(month)} releases</h1>"


def releases_html(releases: list[Release], shown: list[Release], month: str) -> str:
    latest = releases[0].version
    body = "".join(release_html(r, latest) for r in shown)
    return ('      <div class="releases">\n' + body +
            f'        <p class="rel-empty" hidden>No release in {month_name(month)} is marked Breaking.</p>\n'
            "      </div>\n")


def pager_html(releases: list[Release], current: str) -> str:
    ms = months(releases)
    i = ms.index(current)
    newer = ms[i - 1] if i > 0 else None
    older = ms[i + 1] if i + 1 < len(ms) else None
    if not newer and not older:
        return ""
    out = ['      <nav class="month-pager" aria-label="Other months">']
    if newer:
        out.append(f'        <a href="/versions/{newer}/" class="newer">&larr; Newer: {month_name(newer)}</a>')
    if older:
        out.append(f'        <a href="/versions/{older}/" class="older">Older: {month_name(older)} &rarr;</a>')
    out.append("      </nav>")
    return "\n".join(out) + "\n"


def script_html(releases: list[Release]) -> str:
    where = json.dumps({r.version: r.month for r in releases}, separators=(",", ":"))
    return SCRIPT.replace("__WHERE__", where)


SCRIPT = """    <script>
      (function () {
        // An anchor for a release that lives on another month's page goes there.
        var where = __WHERE__;
        var id = decodeURIComponent(location.hash.slice(1));
        if (id && !document.getElementById(id) && where[id]) {
          location.replace("/versions/" + where[id] + "/" + location.search + "#" + id);
          return;
        }
        function reveal() {
          var t = location.hash && document.getElementById(decodeURIComponent(location.hash.slice(1)));
          if (t && t.classList.contains("release") && t.hidden) set(false);
        }
        var list = document.querySelector(".releases");
        var toggle = document.querySelector(".breaking-only");
        var box = toggle && toggle.querySelector("input");
        var empty = document.querySelector(".rel-empty");
        var items = Array.prototype.slice.call(document.querySelectorAll(".release"));
        var months = Array.prototype.slice.call(document.querySelectorAll(".month-nav a, .month-pager a"));
        function set(on) {
          box.checked = on;
          var shown = 0;
          items.forEach(function (el) {
            el.hidden = on && !el.hasAttribute("data-breaking");
            if (!el.hidden) shown++;
          });
          empty.hidden = shown > 0;
          var q = new URLSearchParams(location.search);
          if (on) q.set("breaking", "1"); else q.delete("breaking");
          var s = q.toString() ? "?" + q.toString() : "";
          history.replaceState(null, "", location.pathname + s + location.hash);
          months.forEach(function (a) { a.search = s; });
        }
        if (toggle && list) {
          toggle.hidden = false;
          set(new URLSearchParams(location.search).get("breaking") === "1");
          box.addEventListener("change", function () { set(box.checked); });
        }
        reveal();
        window.addEventListener("hashchange", reveal);
      })();
    </script>
"""


# ---------------------------------------------------------------- pages


def pages(fm: dict, body: str, where: str) -> list[tuple[str, dict, str]]:
    """The versions template rendered once per page: [(url, front matter, body)]."""
    releases = load()
    ms = months(releases)
    newest = ms[0]
    out = []
    for url, month in [("/versions/", newest)] + [(f"/versions/{m}/", m) for m in ms]:
        on_index = url == "/versions/"
        if on_index:
            shown = releases[:HUB_SIZE]
            blocks = {
                "months": hub_months_html(releases),
                "releases": hub_html(releases),
                "pager": "",
                "script": script_html(releases),
            }
        else:
            shown = [r for r in releases if r.month == month]
            blocks = {
                "months": months_html(releases, month, on_index),
                "releases": releases_html(releases, shown, month),
                "pager": pager_html(releases, month),
                "script": script_html(releases),
            }

        def sub(m: re.Match) -> str:
            if m.group(1) not in blocks:
                raise VersionsError(f"{where}: unknown placeholder {{{{versions:{m.group(1)}}}}}")
            return blocks[m.group(1)]
        page_body = re.sub(r"\{\{versions:([a-z]+)\}\}", sub, body)
        page_fm = dict(fm)
        if not on_index:
            # Each month's page has its own heading, matching its title.
            page_body, n = re.subn(r"<h1>.*?</h1>", month_h1(month), page_body, count=1, flags=re.S)
            if n != 1:
                raise VersionsError(f"{where}: no <h1> to give the month's page its own heading")
            b = sum(r.breaking for r in shown)
            span = shown[0].version if len(shown) == 1 else f"{shown[-1].version} to {shown[0].version}"
            page_fm["title"] = f"{month_name(month)} releases · Glyph"
            page_fm["description"] = (f"What changed in each Glyph release of {month_name(month)}: "
                                      f"{span}, {count_label(len(shown), b).replace(' · ', ', ')}. "
                                      "Each with its ship date and a link to its notes.")
        # A page of releases last changed when its newest release shipped.
        page_fm["lastmod"] = max(r.day for r in shown)
        out.append((url, page_fm, page_body))
    return out


def feed() -> str:
    """An Atom feed of the newest releases, each entry dated the day it
    shipped (a release with no `date` gets the first of its month)."""
    releases = load()
    newest = releases[:FEED_SIZE]

    def stamp(day: str) -> str:
        return f"{day}T00:00:00Z"

    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<feed xmlns="http://www.w3.org/2005/Atom">',
        "  <title>Glyph releases</title>",
        "  <subtitle>What changed in each release of Glyph, newest first.</subtitle>",
        f'  <link rel="alternate" type="text/html" href="{ORIGIN}/releases/" />',
        f'  <link rel="self" type="application/atom+xml" href="{ORIGIN}/versions/feed.xml" />',
        f"  <id>{ORIGIN}/versions/</id>",
        f"  <updated>{stamp(max(r.day for r in newest))}</updated>",
        "  <author><name>The Glyph project</name></author>",
    ]
    for r in newest:
        title = f"Glyph {r.version}" + (" (breaking)" if r.breaking else "")
        summary = plain(r.description or r.headline)
        # The link is the release's page; the id stays the month anchor the
        # entry was first published under, so a reader keeps its read state.
        lines += [
            "  <entry>",
            f"    <title>{html.escape(title, quote=False)}</title>",
            f'    <link rel="alternate" type="text/html" href="{ORIGIN}{r.permalink}" />',
            f"    <id>{ORIGIN}{r.month_anchor}</id>",
            f"    <updated>{stamp(r.day)}</updated>",
            f"    <summary>{html.escape(summary, quote=False)}</summary>",
            "  </entry>",
        ]
    lines.append("</feed>")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- release pages

PAGES_DIR = ROOT / "site" / "pages"
RELEASE_HEAD = '<link rel="stylesheet" href="/versions.css" />'
SOURCE_BLOB = "https://github.com/chadetov/glyph/blob/main/"
# The first release whose binary installs with its execute bit (0.1.8's notes).
EXECUTABLE_FROM = "0.1.8"


def notes_html(r: Release) -> str:
    """The notes as the release page shows them. A release in the format has
    its five <h2> sections, which become the site's section headings (each
    with an id and a "#" link). A legacy release's notes go under one "What
    changed" heading, without a leading <h3> that is already the page's
    title."""
    if r.in_format:
        return re.sub(r'<h2 id="([a-z-]+)">', r'<h2 class="block-label" id="\1">', r.body)
    body = r.body
    if r.headline_from == "h3":
        body = re.sub(r"^\s*<h3>.*?</h3>\s*", "", body, count=1, flags=re.S)
    return '<h2 class="block-label" id="what">What changed</h2>\n' + body


def try_html(r: Release) -> str:
    v = esc(r.version)
    old = ""
    if r.key < vkey(EXECUTABLE_FROM):
        old = ('        <p>This version is older than 0.1.8, whose binaries were published without the '
               'Unix execute bit, so on macOS and Linux <code>npx</code> may fail with '
               '<code>EACCES</code>. <a href="/releases/0.1.8/">0.1.8</a> fixed that.</p>\n')
    # {{version}} is filled in after the page is dated, so a new release
    # does not re-date every older release's page.
    return (
        '      <section class="rel-try">\n'
        '        <h2 class="block-label" id="try">Try it</h2>\n'
        f'        <p>Glyph is on npm as <code>@glyphlang/glyph</code>. Run {v} once, without installing anything:</p>\n'
        f"<pre>npx -y @glyphlang/glyph@{v} --version</pre>\n"
        "        <p>Or pin it in a project. A Glyph project pins its compiler to an exact version, so an upgrade "
        "only happens when you make one:</p>\n"
        f"<pre>npm install -D --save-exact @glyphlang/glyph@{v}</pre>\n"
        + old
        + '        <p>The newest release is <a href="/releases/{{version}}/">{{version}}</a>. '
        '<a href="/start/">Start in 10 minutes</a> walks through a first project.</p>\n'
        "      </section>\n"
    )


def related_html(r: Release, where: str, parse_front, versions: set[str]) -> str:
    items = []
    for href in r.related:
        m = re.fullmatch(r"/releases/(\d+\.\d+\.\d+)/", href)
        if m:
            if m.group(1) not in versions:
                raise VersionsError(f"{where}: related {href} is not a release")
            title, desc = f"Glyph {m.group(1)}", ""
        else:
            src = PAGES_DIR / href.strip("/") / "index.html"
            if not src.is_file():
                raise VersionsError(f"{where}: related {href} is not a page under site/pages/")
            pfm, _ = parse_front(src)
            title = re.sub(r"\s*·\s*Glyph$", "", pfm["title"])
            desc = pfm.get("description", "")
        items.append(f'          <li><a href="{href}">{title}</a>'
                     + (f'<span class="rel-rel-desc">{desc}</span>' if desc else "") + "</li>\n")
    items.append(f'          <li><a href="{r.month_anchor}">Every release of {month_name(r.month)}</a></li>\n')
    items.append('          <li><a href="/releases/">All releases, newest first</a></li>\n')
    return ('      <section class="rel-related">\n'
            '        <h2 class="block-label" id="related">Related</h2>\n'
            '        <ul class="rel-related-list">\n' + "".join(items) + "        </ul>\n"
            "      </section>\n")


def release_page(r: Release, newer: Release | None, older: Release | None, where: str,
                 parse_front, versions: set[str]) -> tuple[str, dict, str]:
    tags = tags_html(r, None)
    lede = f'      <p class="short-answer">{r.description}</p>\n' if r.description else ""
    body = (
        f'      <p class="q-eyebrow"><a href="/releases/">Releases</a> &middot; Glyph {esc(r.version)}</p>\n'
        f'      <h1 class="q-title">{r.stem}</h1>\n'
        '      <div class="rel-meta">\n'
        f'        <span class="rel-meta-ver">Glyph {esc(r.version)}</span>\n'
        + (f"        {tags}\n" if tags else "")
        + f'        {date_html(r)}\n'
        "      </div>\n"
        + lede
        + '      <div class="detail rel-notes">\n'
        f"{notes_html(r)}\n"
        "      </div>\n"
        + try_html(r)
        + related_html(r, where, parse_front, versions)
    )
    fm = {
        "title": r.page_title,
        "description": r.summary,
        "layout": "article",
        "article_class": "release-page",
        "nav": "releases",
        "head": RELEASE_HEAD,
        "published": r.day,
        "release": r.version,
        "edit_url": SOURCE_BLOB + r.path.relative_to(ROOT).as_posix(),
    }
    if older:
        fm["prev"] = f"{older.permalink} | &larr; Older | Glyph {older.version}"
    if newer:
        fm["next"] = f"{newer.permalink} | Newer &rarr; | Glyph {newer.version}"
    return r.permalink, fm, body


def index_html(releases: list[Release]) -> str:
    """Every release, newest first, under its month."""
    latest = releases[0].version
    out = ['      <label class="breaking-only rel-filter" hidden><input type="checkbox" /> Breaking only</label>',
           '      <div class="rel-all">']
    for m in months(releases):
        rs = [r for r in releases if r.month == m]
        b = sum(r.breaking for r in rs)
        out.append(f'        <section class="rel-month" data-month="{m}">')
        out.append(f'          <h2 class="rel-month-title" id="{m}">{month_name(m)} '
                   f'<span class="rel-month-count">{count_label(len(rs), b)}</span></h2>')
        out.append('          <ol class="rel-index">')
        for r in rs:
            attr = " data-breaking" if r.breaking else ""
            out.append(f'            <li class="ri"{attr}><a class="ri-ver" href="{r.permalink}">{esc(r.version)}</a>'
                       f'{tags_html(r, latest)}{date_html(r)}<span class="ri-headline">{r.headline}</span></li>')
        out += ["          </ol>", "        </section>"]
    out.append('        <p class="rel-empty" hidden>No release is marked Breaking.</p>')
    out.append("      </div>")
    return "\n".join(out) + "\n"


INDEX_SCRIPT = """    <script>
      (function () {
        var toggle = document.querySelector(".rel-filter");
        if (!toggle) return;
        var box = toggle.querySelector("input");
        var empty = document.querySelector(".rel-empty");
        var months = Array.prototype.slice.call(document.querySelectorAll(".rel-month"));
        function set(on) {
          box.checked = on;
          var total = 0;
          months.forEach(function (sec) {
            var shown = 0;
            sec.querySelectorAll(".ri").forEach(function (li) {
              li.hidden = on && !li.hasAttribute("data-breaking");
              if (!li.hidden) shown++;
            });
            sec.hidden = shown === 0;
            total += shown;
          });
          empty.hidden = total > 0;
          var q = new URLSearchParams(location.search);
          if (on) q.set("breaking", "1"); else q.delete("breaking");
          var s = q.toString() ? "?" + q.toString() : "";
          history.replaceState(null, "", location.pathname + s + location.hash);
        }
        toggle.hidden = false;
        set(new URLSearchParams(location.search).get("breaking") === "1");
        box.addEventListener("change", function () { set(box.checked); });
      })();
    </script>
"""


def release_pages(fm: dict, body: str, where: str, parse_front) -> list[tuple[str, dict, str]]:
    """The /releases/ index, rendered from its template, and one page per
    release: [(url, front matter, body)]."""
    releases = load()
    blocks = {"index": index_html(releases), "script": INDEX_SCRIPT}

    def sub(m: re.Match) -> str:
        if m.group(1) not in blocks:
            raise VersionsError(f"{where}: unknown placeholder {{{{relpages:{m.group(1)}}}}}")
        return blocks[m.group(1)]
    out = [("/releases/", dict(fm), re.sub(r"\{\{relpages:([a-z]+)\}\}", sub, body))]
    versions = {r.version for r in releases}
    for i, r in enumerate(releases):
        newer = releases[i - 1] if i > 0 else None
        older = releases[i + 1] if i + 1 < len(releases) else None
        out.append(release_page(r, newer, older, r.path.relative_to(ROOT).as_posix(), parse_front, versions))
    return out


# ---------------------------------------------------------------- quotes

BREAKING_COST_SHOWN = 6
_SENTENCE_END = re.compile(r"(?<=[.!?])\s+(?=(?:<[^>]+>)*[A-Z])")


def apps_sentence(r: Release) -> str | None:
    """The sentence in a release's notes that says what happened to the
    example apps, as written, or None when the notes say nothing about them."""
    for m in re.finditer(r"<p>(.*?)</p>", r.body, re.S):
        for sentence in _SENTENCE_END.split(m.group(1)):
            if "example apps" in re.sub(r"<[^>]+>", "", sentence):
                return " ".join(sentence.split())
    return None


def breaking_cost(releases: list[Release], loc: str = "en") -> str:
    """The newest Breaking releases with what each note says about the
    example apps. The quotes stay English on a translated page (the notes
    are dated records) and are marked so; the sentence for a note that
    says nothing is translated."""
    rows = []
    for r in [r for r in releases if r.breaking][:BREAKING_COST_SHOWN]:
        said = apps_sentence(r)
        if said:
            text = f"&ldquo;{said}&rdquo;" if loc == "en" else f'<span lang="en">&ldquo;{said}&rdquo;</span>'
        else:
            text = site_i18n.strings(loc)("versions.no_quote")
        rows.append(f'          <li><a href="{r.permalink}">{r.version}</a>: {text}</li>\n')
    return '        <ul class="cost-list">\n' + "".join(rows) + "        </ul>\n"


def expand_quotes(body: str, where: str, loc: str = "en") -> str:
    """Replace every `{{releases:...}}` placeholder in a page body, in the
    language of `loc`."""
    if "{{releases:" not in body:
        return body
    releases = load()
    blocks = {
        "count": lambda: str(len(releases)),
        "breaking": lambda: str(sum(r.breaking for r in releases)),
        "latest": lambda: releases[0].version,
        "month-count": lambda: str(sum(r.month == releases[0].month for r in releases)),
        "month-start": lambda: site_i18n.strings(loc).date(f"{releases[0].month}-01"),
        "latest-date": lambda: site_i18n.strings(loc).date(releases[0].day),
        "breaking-cost": lambda: breaking_cost(releases, loc),
    }

    def sub(m: re.Match) -> str:
        name = m.group(1)
        if name not in blocks:
            raise VersionsError(f"{where}: unknown placeholder {{{{releases:{name}}}}}")
        return blocks[name]()
    return re.sub(r"\{\{releases:([a-z-]+)\}\}", sub, body)


def newest_source() -> pathlib.Path:
    """The source file of the newest release's notes."""
    return load()[0].path
