#!/usr/bin/env python3
"""Site consistency checks for web/ (run in CI and locally).

Fails (exit 1) on:
  - an internal link that resolves to no file (href/src starting with "/")
  - an HTML file that isn't well-formed (unbalanced tags)
  - an answers sub-nav that is missing an existing answer page, or points at one
    that doesn't exist
  - a self-canonical, indexable page that sitemap.xml does not list, a
    sitemap entry for a page that is not one (or no longer exists), or a
    canonical pointing at a page the sitemap does not list
  - JSON-LD that does not parse, an @id reference that resolves to no node on
    the page or on the home page, or a page (other than a home page and the
    404) without a BreadcrumbList

Warns, without failing, on a meta description over 200 characters.

External links (http/https/mailto) and in-page fragments (#...) are not checked.
Run from the repo root: python3 scripts/check_site.py
"""
import json
import os
import re
import sys
from html.parser import HTMLParser

WEB = "web"
VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link",
        "meta", "param", "source", "track", "wbr"}
errors = []


class Balance(HTMLParser):
    def __init__(self):
        super().__init__()
        self.stack = []
        self.bad = []

    def handle_starttag(self, tag, attrs):
        if tag not in VOID:
            self.stack.append(tag)

    def handle_endtag(self, tag):
        if tag in VOID:
            return
        if self.stack and self.stack[-1] == tag:
            self.stack.pop()
        else:
            self.bad.append(tag)


def html_files():
    for root, _dirs, files in os.walk(WEB):
        for f in files:
            if f.endswith(".html"):
                yield os.path.join(root, f)


def resolves(link):
    """Does an internal absolute link ("/foo/", "/foo.txt") map to a real file?

    Models the deployed _site layout (see .github/workflows/playground.yml): the
    site root is web/, and /playground is the top-level playground/ dir merged in
    at deploy time.
    """
    path = link.split("#")[0].split("?")[0]
    if not path.startswith("/"):
        return True  # relative or external handled elsewhere
    rel = path.lstrip("/")
    # /playground[/...] is deployed from the repo-root playground/ dir.
    if rel == "playground" or rel.startswith("playground/"):
        base = os.path.join("playground", rel[len("playground"):].lstrip("/"))
    else:
        base = os.path.join(WEB, rel)
    if path.endswith("/") or rel == "":
        return os.path.isfile(os.path.join(base, "index.html"))
    if os.path.isfile(base):
        return True
    # extensionless: allow /foo -> foo/index.html
    return os.path.isfile(os.path.join(base, "index.html"))


def check_links_and_wellformed():
    href = re.compile(r'(?:href|src)="([^"]+)"')
    for f in sorted(html_files()):
        text = open(f).read()
        b = Balance()
        b.feed(text)
        if b.bad or b.stack:
            errors.append(f"{f}: not well-formed (bad={b.bad[:3]} unclosed={b.stack[-3:]})")
        for link in href.findall(text):
            if link.startswith("/") and not resolves(link):
                errors.append(f"{f}: dead internal link -> {link}")


def check_answers_subnav():
    ans_dir = os.path.join(WEB, "answers")
    if not os.path.isdir(ans_dir):
        return
    dirs = {d for d in os.listdir(ans_dir)
            if os.path.isdir(os.path.join(ans_dir, d))}
    # Every answer page's sub-nav must list exactly the set of answer dirs.
    slug_re = re.compile(r'href="/answers/([a-z-]+)/"')
    for d in sorted(dirs):
        idx = os.path.join(ans_dir, d, "index.html")
        if not os.path.isfile(idx):
            continue
        text = open(idx).read()
        m = re.search(r'<div class="subnav[^"]*">(.*?)</div>', text, re.DOTALL)
        if not m:
            errors.append(f"answers/{d}: no sub-nav listing the answers")
            continue
        listed = set(slug_re.findall(m.group(1)))
        missing = dirs - listed
        extra = listed - dirs
        if missing:
            errors.append(f"answers/{d}: sub-nav missing pages {sorted(missing)}")
        if extra:
            errors.append(f"answers/{d}: sub-nav lists nonexistent pages {sorted(extra)}")


CANONICAL = re.compile(r'<link rel="canonical" href="([^"]+)"')
NOINDEX = re.compile(r'<meta name="robots" content="[^"]*noindex')


def page_meta(path):
    """(canonical URL or None, noindex?) of a served HTML file."""
    text = open(path).read()
    m = CANONICAL.search(text)
    return (m.group(1) if m else None), bool(NOINDEX.search(text))


SITEMAP_LOCALES = {"pt-br", "es", "ja", "tr", "zh-cn", "ko", "de", "ru", "th"}


def check_sitemap():
    """The sitemaps list exactly the pages a crawler should index.

    sitemap.xml is an index naming one sitemap per language
    (sitemap-en.xml, sitemap-<locale>.xml); each page is in the one for its
    language, and in no other.

    The rule: a served page belongs in the sitemap when it is indexable (no
    robots noindex) and its canonical is its own URL. A page whose canonical
    points elsewhere is left out, because a sitemap entry that names another URL as
    the real one is the conflict search consoles report. A page with no
    canonical counts as its own canonical. Every served page is held to the
    rule in both directions: a page that qualifies and is missing is an
    omission, and a listed page that does not qualify, or serves nothing, is
    an error. A canonical that points elsewhere must point at a listed page,
    so moving a page's canonical cannot quietly drop both from the sitemap.

    The sitemap used to be hand-maintained, so a new page reached the site and
    never reached a crawler. scripts/build_site.py now generates it, with each
    <lastmod> from site/lastmod.json (see its docstring), and this check still
    holds the served set and the sitemap to each other. check_site_built.py
    keeps the dates current.
    """
    sm = os.path.join(WEB, "sitemap.xml")
    if not os.path.isfile(sm):
        errors.append("web/sitemap.xml is missing")
        return
    index = open(sm).read()
    if "<sitemapindex" not in index:
        errors.append("sitemap.xml: is not a sitemap index naming the per-language sitemaps")
        return
    children = re.findall(r"<loc>https://glyphlang\.io/(sitemap-[a-z-]+\.xml)</loc>", index)
    if len(children) != len(re.findall(r"<loc>", index)):
        errors.append("sitemap.xml: names something other than a web/sitemap-<language>.xml file")
    if "sitemap-en.xml" not in children:
        errors.append("sitemap.xml: does not name sitemap-en.xml")
    listed = set()
    for child in children:
        path = os.path.join(WEB, child)
        if not os.path.isfile(path):
            errors.append(f"sitemap.xml: names {child}, which does not exist")
            continue
        text = open(path).read()
        if "<changefreq>" in text or "<priority>" in text:
            errors.append(f"{child}: carries changefreq or priority, which the generator no longer writes")
        locs = re.findall(r"<loc>https://glyphlang\.io(/[^<]*)</loc>", text)
        lang = child.removeprefix("sitemap-").removesuffix(".xml")
        for url in locs:
            first = url.strip("/").split("/")[0]
            if (lang == "en") == (first in SITEMAP_LOCALES) or (lang != "en" and first != lang):
                errors.append(f"{child}: lists {url}, which is not a page in that language")
            if url in listed:
                errors.append(f"{child}: lists {url}, which another sitemap lists too")
            listed.add(url)
    for f in sorted(os.listdir(WEB)):
        if re.fullmatch(r"sitemap-[a-z-]+\.xml", f) and f not in children:
            errors.append(f"web/{f}: a sitemap that sitemap.xml does not name")

    pages = {}
    for root, _dirs, files in os.walk(WEB):
        if "index.html" in files:
            rel = os.path.relpath(root, WEB)
            pages["/" if rel == "." else f"/{rel}/"] = os.path.join(root, "index.html")
    # /playground is the repo-root playground/ dir, merged in at deploy time.
    if os.path.isfile(os.path.join("playground", "index.html")):
        pages["/playground/"] = os.path.join("playground", "index.html")

    belongs = set()
    for url, path in sorted(pages.items()):
        canonical, noindex = page_meta(path)
        own = canonical in (None, "https://glyphlang.io" + url)
        if own and not noindex:
            belongs.add(url)
        elif not own and canonical.removeprefix("https://glyphlang.io") not in listed:
            errors.append(f"{url}: canonical {canonical} is not a page in sitemap.xml")
        if url in listed and not own:
            errors.append(f"sitemap.xml: lists {url}, whose canonical is {canonical}")
        if url in listed and noindex:
            errors.append(f"sitemap.xml: lists {url}, which is noindex")

    for path in sorted(belongs - listed):
        errors.append(f"sitemap.xml: no entry for {path}")
    for path in sorted(listed - set(pages)):
        errors.append(f"sitemap.xml: entry for {path}, which serves no page")


LD_BLOCK = re.compile(r'<script type="application/ld\+json">(.*?)</script>', re.S)
HOMES = {"/"} | {f"/{loc}/" for loc in ("pt-br", "es", "ja", "tr", "zh-cn", "ko", "de", "ru", "th")}


def ld_nodes(value, defined, refs):
    """Walk JSON-LD: a dict with @type and @id defines that id; a dict that
    holds nothing but @id refers to one."""
    if isinstance(value, dict):
        if set(value) == {"@id"}:
            refs.add(value["@id"])
        elif "@id" in value and "@type" in value:
            defined.add(value["@id"])
        for v in value.values():
            ld_nodes(v, defined, refs)
    elif isinstance(value, list):
        for v in value:
            ld_nodes(v, defined, refs)


def check_structured_data():
    """Every JSON-LD block parses, every @id it refers to is defined on the
    same page (an inner page carries a minimal node for the site, the project
    and the language rather than a bare reference to the home page's; see
    scripts/site_jsonld.py), and every page but
    a home page and a 404 page (in any language) carries a BreadcrumbList."""
    pages = {}
    for f in sorted(html_files()):
        rel = os.path.relpath(f, WEB)
        url = "/" + rel.removesuffix("index.html") if rel.endswith("index.html") else "/" + rel
        defined, refs, types = set(), set(), set()
        for block in LD_BLOCK.findall(open(f).read()):
            try:
                data = json.loads(block)
            except json.JSONDecodeError as e:
                errors.append(f"{f}: JSON-LD does not parse: {e}")
                continue
            ld_nodes(data, defined, refs)
            for node in data.get("@graph", [data]):
                types.add(node.get("@type"))
        pages[url] = (f, defined, refs, types)
    for url, (f, defined, refs, types) in sorted(pages.items()):
        for ref in sorted(refs - defined):
            errors.append(f"{f}: JSON-LD refers to {ref} by @id alone, and this page does not define it; "
                          "search engines read each page's structured data on its own")
        if url not in HOMES and not url.endswith("/404.html") and "BreadcrumbList" not in types:
            errors.append(f"{f}: no BreadcrumbList in its JSON-LD")


DESCRIPTION = re.compile(r'<meta name="description" content="([^"]*)"')
DESCRIPTION_WARN = 200
warnings = []


def check_descriptions():
    """Warn, without failing, on a meta description over 200 characters.
    Search results cut descriptions at roughly 155 to 160 and a long one is
    likelier to be replaced with text the engine picks; 120 to 160 is the
    target, and 200 leaves room for translations, which run longer."""
    for f in sorted(html_files()):
        m = DESCRIPTION.search(open(f).read())
        if m and len(m.group(1)) > DESCRIPTION_WARN:
            warnings.append(f"{f}: meta description is {len(m.group(1))} characters (aim for 120 to 160)")


def check_css_balanced():
    """Every stylesheet the site serves has balanced braces outside comments
    and strings. An unclosed @media block once swallowed every rule after it,
    so the desktop lost its styles while phones looked fine."""
    root = os.path.dirname(WEB) if os.path.basename(WEB) == "web" else "."
    sources = []
    for base in ("site", WEB):
        d = os.path.join(root, base) if not os.path.isabs(base) else base
        for dirpath, _, files in os.walk(d):
            sources += [os.path.join(dirpath, f) for f in files if f.endswith(".css")]
    for path in sorted(set(sources)):
        text = open(path, encoding="utf-8").read()
        text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
        text = re.sub(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'', '""', text)
        depth, line, opened = 0, 1, []
        for ch in text:
            if ch == "\n":
                line += 1
            elif ch == "{":
                depth += 1
                opened.append(line)
            elif ch == "}":
                depth -= 1
                if depth < 0:
                    errors.append(f"{path}: a closing brace at line {line} has no opening brace")
                    break
                opened.pop()
        if depth > 0:
            errors.append(f"{path}: {depth} unclosed brace(s); the outermost opened near line {opened[0]}")


def main():
    if not os.path.isdir(WEB):
        print(f"no {WEB}/ directory; run from the repo root", file=sys.stderr)
        return 1
    check_links_and_wellformed()
    check_answers_subnav()
    check_sitemap()
    check_structured_data()
    check_descriptions()
    check_css_balanced()
    for w in warnings:
        print(f"warning: {w}")
    if errors:
        print("site check FAILED:")
        for e in errors:
            print(f"  - {e}")
        return 1
    print("site check OK (links resolve, HTML well-formed, sub-nav and sitemap complete, JSON-LD resolves, CSS balanced)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
