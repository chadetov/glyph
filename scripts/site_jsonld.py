"""The site's structured data: one JSON-LD graph per page.

The home page (and each translated home) carries the entities the rest of the
site points at, each with a stable @id:

  https://glyphlang.io/#website   WebSite
  https://glyphlang.io/#project   Organization, "The Glyph project"
  https://glyphlang.io/#software  SoftwareApplication, the compiler on npm
  https://glyphlang.io/#source    SoftwareSourceCode, the GitHub repository
  https://glyphlang.io/#language  ComputerLanguage, Glyph itself

The language node carries a disambiguatingDescription and sameAs links to
the identifiers no other "Glyph" shares: the repository, the npm package and
the VS Code Marketplace listing. The compiler (SoftwareApplication) is
`about` the language, and so is every article.

Every other page carries a BreadcrumbList built from its URL path and the
titles of the pages along it (a release's page is named by its version:
Glyph > Releases > 0.1.230). Articles (the answers, the pages for TypeScript
developers, teams and agent builders, the design and pillar pages,
/start/, each TypeScript case's page under /catches/, each diary post, and
each release's page under /releases/) add a TechArticle whose dateModified is the page's date from
site/lastmod.json (a release's page adds datePublished, the day it shipped), and /answers/ adds a CollectionPage listing every answer
in sub-nav order. Search engines read structured data one page at a time,
so a page that names the site, the project or the language carries a
minimal node for it (@type, @id, name, url) rather than a bare @id that only
the home page defines; scripts/check_site.py fails on a bare reference to an
@id the page does not define.

A comparison article names the other projects it covers in `mentions`, from
MENTIONS below: each node's url is the project's own site, and its sameAs
lists only the Wikipedia and Wikidata entries checked to be that project (the
Wikidata id read from the Wikipedia page's own wikibase_item). A project with
no such entry gets no sameAs rather than a guessed one.

There is no FAQPage (no longer a rich result) and nothing about ratings or
reviews, which do not exist.

Python standard library only.
"""
from __future__ import annotations

import html
import json
import re

ORIGIN = "https://glyphlang.io"
WEBSITE = f"{ORIGIN}/#website"
PROJECT = f"{ORIGIN}/#project"
SOFTWARE = f"{ORIGIN}/#software"
SOURCE = f"{ORIGIN}/#source"
LANGUAGE = f"{ORIGIN}/#language"
REPO = "https://github.com/chadetov/glyph"
NPM = "https://www.npmjs.com/package/@glyphlang/glyph"
# The extension's id is publisher.name from editors/vscode/package.json
# (chadetov, glyph-vscode); the Marketplace serves a listing at this address
# for every id.
MARKETPLACE = "https://marketplace.visualstudio.com/items?itemName=chadetov.glyph-vscode"
# The language's Wikidata item, which names this site, the repository and the npm
# package, and is what tells it apart from other projects called Glyph.
WIKIDATA = "https://www.wikidata.org/wiki/Q142504129"
DEFINITION = "Glyph is a statically typed programming language that compiles to readable TypeScript."
DISAMBIGUATION = ("A statically typed language that compiles to TypeScript; npm package @glyphlang/glyph; "
                  "source github.com/chadetov/glyph. Not related to GlyphLang (glyphlang.dev).")


def ref_website() -> dict:
    return {"@type": "WebSite", "@id": WEBSITE, "name": "Glyph", "url": f"{ORIGIN}/"}


def ref_project() -> dict:
    return {"@type": "Organization", "@id": PROJECT, "name": "The Glyph project", "url": f"{ORIGIN}/"}


def ref_language() -> dict:
    return {"@type": "ComputerLanguage", "@id": LANGUAGE, "name": "Glyph", "url": f"{ORIGIN}/"}
# The licence is MIT OR Apache-2.0: either, at the user's choice.
LICENSES = ["https://opensource.org/licenses/MIT", "https://www.apache.org/licenses/LICENSE-2.0"]
# The npm package ships binaries for darwin-arm64, darwin-x64, linux-arm64,
# linux-x64 and win32-x64 (npm/glyph/package.json, optionalDependencies).
OPERATING_SYSTEMS = "macOS, Linux, Windows"

def _lang(name: str, url: str, wiki: str = "", qid: str = "", kind: str = "ComputerLanguage") -> dict:
    node = {"@type": kind, "name": name, "url": url}
    if wiki:
        node["sameAs"] = [f"https://en.wikipedia.org/wiki/{wiki}", f"https://www.wikidata.org/wiki/{qid}"]
    return node


# The projects a comparison page covers, by English URL. Checked 2026-12-11.
MENTIONS = {
    "/design/vs-rescript-gleam-elm/": [
        _lang("TypeScript", "https://www.typescriptlang.org/", "TypeScript", "Q978185"),
        _lang("JSDoc", "https://www.typescriptlang.org/docs/handbook/jsdoc-supported-types.html", "JSDoc", "Q2089685"),
        _lang("Flow", "https://flow.org/"),
        _lang("ReScript", "https://rescript-lang.org/", "ReScript", "Q116885321"),
        _lang("Elm", "https://elm-lang.org/", "Elm_(programming_language)", "Q5366250"),
        _lang("PureScript", "https://www.purescript.org/", "PureScript", "Q65082796"),
        _lang("Gleam", "https://gleam.run/", "Gleam_(programming_language)", "Q66370905"),
        _lang("Reason", "https://reasonml.github.io/", "Reason_(programming_language)", "Q63565848"),
        _lang("Melange", "https://melange.re/", kind="SoftwareApplication"),
        _lang("Dart", "https://dart.dev/", "Dart_(programming_language)", "Q406009"),
        _lang("Kotlin", "https://kotlinlang.org/", "Kotlin", "Q3816639"),
    ],
}


# URL prefixes whose pages are articles.
ARTICLES = ("/answers/", "/from-typescript/", "/teams/", "/agents/", "/design/", "/pillars/", "/start/",
            "/catches/", "/diary/")


def plain(text: str) -> str:
    """Front-matter text, which may hold entities and inline tags, as text."""
    return html.unescape(re.sub(r"<[^>]+>", "", text)).strip()


RELEASE_PAGE = re.compile(r"/releases/(\d+\.\d+\.\d+)/")


def is_article(url: str) -> bool:
    if RELEASE_PAGE.fullmatch(url):
        return True
    return url not in ("/answers/", "/catches/", "/diary/") and url.startswith(ARTICLES)


def site_nodes(version: str, languages: list[str]) -> list[dict]:
    return [
        {"@type": "WebSite", "@id": WEBSITE, "url": f"{ORIGIN}/", "name": "Glyph",
         "inLanguage": languages, "publisher": {"@id": PROJECT}},
        {"@type": "Organization", "@id": PROJECT, "name": "The Glyph project", "url": f"{ORIGIN}/",
         "logo": {"@type": "ImageObject", "url": f"{ORIGIN}/apple-touch-icon.png", "width": 180, "height": 180},
         "sameAs": [REPO, NPM, MARKETPLACE]},
        {"@type": "ComputerLanguage", "@id": LANGUAGE, "name": "Glyph", "url": f"{ORIGIN}/",
         "description": DEFINITION, "disambiguatingDescription": DISAMBIGUATION,
         "sameAs": [REPO, NPM, MARKETPLACE, WIKIDATA]},
        {"@type": "SoftwareApplication", "@id": SOFTWARE, "name": "Glyph", "url": f"{ORIGIN}/",
         "applicationCategory": "DeveloperApplication", "operatingSystem": OPERATING_SYSTEMS,
         "softwareRequirements": "Node.js 18 or later", "softwareVersion": version,
         "downloadUrl": NPM, "installUrl": f"{ORIGIN}/start/", "releaseNotes": f"{ORIGIN}/releases/",
         "license": LICENSES, "isAccessibleForFree": True,
         "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
         "about": {"@id": LANGUAGE}, "publisher": {"@id": PROJECT}},
        {"@type": "SoftwareSourceCode", "@id": SOURCE, "name": "Glyph compiler", "codeRepository": REPO,
         "programmingLanguage": "Rust", "license": LICENSES, "targetProduct": {"@id": SOFTWARE},
         "publisher": {"@id": PROJECT}},
    ]


def breadcrumbs(url: str, titles: dict[str, str], page: str, localize=lambda href: href) -> dict:
    """Home, then each ancestor of `url` that is a page, then the page. On a
    translated page, `titles` holds the translated titles and `localize`
    maps an English URL to this language's when it has one."""
    items, path = [("Glyph", "/")], "/"
    for part in url.strip("/").split("/"):
        path += part + "/"
        release = RELEASE_PAGE.fullmatch(path)
        if release:
            # A release's page is its version in a trail: Home > Releases > 0.1.230.
            items.append((release.group(1), path))
        elif path in titles:
            # The part of a title before " · " is its short name: "Answers
            # · straight replies to ..." is "Answers" in a trail.
            items.append((titles[path].split(" · ")[0], path))
    return {"@type": "BreadcrumbList", "@id": f"{page}#breadcrumb",
            "itemListElement": [{"@type": "ListItem", "position": i, "name": plain(name),
                                 "item": f"{ORIGIN}{localize(href)}"}
                                for i, (name, href) in enumerate(items, start=1)]}


def graph(*, url: str, here: str, lang: str, title: str, description: str, date: str, version: str,
          titles: dict[str, str], languages: list[str], answers: list[str],
          localize=lambda href: href, published: str | None = None, release: str | None = None) -> str:
    """The <script type="application/ld+json"> block for one page. `url` is
    the English URL, `here` this rendering's, `titles` the short title of every
    English page by URL, `answers` the answer URLs in sub-nav order. A
    release's page passes `published`, the day it shipped, and `release`,
    its version: its TechArticle's headline is the title without the
    " · Glyph <version>" the <title> ends with, and it carries
    datePublished and the version."""
    page = f"{ORIGIN}{here}"
    nodes: list[dict] = []
    if url == "/":
        nodes += site_nodes(version, languages)
        nodes.append({"@type": "WebPage", "@id": f"{page}#webpage", "url": page, "name": plain(title),
                      "description": plain(description), "inLanguage": lang, "isPartOf": {"@id": WEBSITE},
                      "about": {"@id": LANGUAGE}, "dateModified": date})
    else:
        nodes.append(breadcrumbs(url, titles, page, localize))
    if is_article(url):
        nodes.append({"@type": "TechArticle", "@id": f"{page}#article", "headline": plain(title)[:110],
                      "description": plain(description), "url": page, "inLanguage": lang,
                      "dateModified": date, "image": f"{ORIGIN}/og.png",
                      "isPartOf": ref_website(), "about": ref_language(),
                      "author": ref_project(), "publisher": ref_project(),
                      "breadcrumb": {"@id": f"{page}#breadcrumb"}})
        if url in MENTIONS:
            nodes[-1]["mentions"] = MENTIONS[url]
        if release:
            stem = plain(title).removesuffix(f" · Glyph {release}")
            nodes[-1]["headline"] = stem[:110]
            nodes[-1]["version"] = release
        if published:
            nodes[-1]["datePublished"] = published
    if url == "/answers/":
        nodes.append({"@type": "CollectionPage", "@id": f"{page}#webpage", "url": page, "name": plain(title),
                      "description": plain(description), "inLanguage": lang, "dateModified": date,
                      "isPartOf": ref_website(), "about": ref_language(),
                      "breadcrumb": {"@id": f"{page}#breadcrumb"},
                      "mainEntity": {"@type": "ItemList", "numberOfItems": len(answers),
                                     "itemListElement": [{"@type": "ListItem", "position": i,
                                                          "url": f"{ORIGIN}{localize(a)}", "name": plain(titles[a])}
                                                         for i, a in enumerate(answers, start=1)]}})
    data = json.dumps({"@context": "https://schema.org", "@graph": nodes}, ensure_ascii=False,
                      separators=(",", ":"))
    # Nothing in the data may close the script element early.
    data = data.replace("</", "<\\/")
    return f'    <script type="application/ld+json">{data}</script>\n'
