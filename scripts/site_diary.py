"""The diary: one post per design decision, its index and its feed.

A post is an ordinary page, site/pages/diary/<slug>/index.html, with two
front-matter keys only a post may set:

    date: 2026-12-06
    covers: 0.1.184, 0.1.199, 0.1.200

`date` is the day the post was published, YYYY-MM-DD. A post is dated the
day it goes up and is never backdated to the releases it describes; those
are what `covers` lists, the versions the decision shipped in (or is
scheduled for, when the post says so).

scripts/build_site.py hands every page body to expand(), which fills two
placeholders:

  {{diary:posts}}     on /diary/: a card per post, newest first
  {{diary:dateline}}  on a post: its date and the releases it covers, as
                      inline text (a post puts it in its eyebrow line)

and writes feed() to web/diary/feed.xml, an Atom feed of every post.

Python standard library only.
"""
from __future__ import annotations

import dataclasses
import datetime
import html
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
DIARY = ROOT / "site" / "pages" / "diary"
ORIGIN = "https://glyphlang.io"
VERSION = re.compile(r"0\.\d+\.\d+")


class DiaryError(Exception):
    pass


@dataclasses.dataclass
class Post:
    url: str
    title: str
    description: str
    date: str
    covers: list[str]


def short_title(title: str) -> str:
    return title.rsplit(" · ", 1)[0] if title.endswith(" · Glyph") else title


def load(parse_front) -> list[Post]:
    """Every post, newest first. `parse_front` is build_site's, so a post's
    front matter is read by the same rules as any page's."""
    posts = []
    for path in sorted(DIARY.glob("*/index.html")):
        where = str(path.relative_to(ROOT))
        fm, _ = parse_front(path)
        for key in ("date", "covers"):
            if not fm.get(key):
                raise DiaryError(f"{where}: a diary post needs {key!r} in its front matter")
        try:
            datetime.date.fromisoformat(fm["date"])
        except ValueError:
            raise DiaryError(f"{where}: date {fm['date']!r} is not YYYY-MM-DD") from None
        covers = [c.strip() for c in fm["covers"].split(",")]
        bad = [c for c in covers if not VERSION.fullmatch(c)]
        if bad:
            raise DiaryError(f"{where}: covers lists {bad!r}, which are not versions like 0.1.199")
        url = "/" + path.relative_to(ROOT / "site" / "pages").parent.as_posix() + "/"
        posts.append(Post(url, short_title(fm["title"]), fm["description"], fm["date"], covers))
    return sorted(posts, key=lambda p: (p.date, p.url), reverse=True)


def check_keys(fm: dict, url: str, where: str) -> None:
    """`date` and `covers` belong to diary posts and nothing else."""
    is_post = url.startswith("/diary/") and url != "/diary/"
    for key in ("date", "covers"):
        if key in fm and not is_post:
            raise DiaryError(f"{where}: {key!r} is only for a diary post under site/pages/diary/<slug>/")


def human_date(iso: str) -> str:
    d = datetime.date.fromisoformat(iso)
    return f"{d.day} {d.strftime('%B')} {d.year}"


def covers_text(covers: list[str]) -> str:
    if len(covers) == 1:
        return f"Covers {covers[0]}"
    return "Covers " + ", ".join(covers[:-1]) + " and " + covers[-1]


def expand(body: str, url: str, where: str, parse_front) -> str:
    if "{{diary:" not in body:
        return body
    posts = load(parse_front)

    def card(p: Post) -> str:
        return (f'          <a class="a-card" href="{p.url}"><span class="n">'
                f'<time datetime="{p.date}">{human_date(p.date)}</time> &middot; '
                f'{html.escape(covers_text(p.covers))}</span>'
                f'<span class="q">{p.title}</span><p>{p.description}</p></a>')

    def dateline() -> str:
        post = next((p for p in posts if p.url == url), None)
        if post is None:
            raise DiaryError(f"{where}: {{{{diary:dateline}}}} is only for a diary post")
        return (f'<time datetime="{post.date}">{human_date(post.date)}</time> &middot; '
                f'{html.escape(covers_text(post.covers))}')

    blocks = {
        "posts": lambda: "\n".join(card(p) for p in posts),
        "dateline": dateline,
    }

    def sub(m: re.Match) -> str:
        name = m.group(1)
        if name not in blocks:
            raise DiaryError(f"{where}: unknown placeholder {{{{diary:{name}}}}}")
        return blocks[name]()
    return re.sub(r"\{\{diary:([a-z-]+)\}\}", sub, body)


def feed(parse_front) -> str:
    """An Atom feed of every post, each entry dated the day it was published."""
    posts = load(parse_front)

    def stamp(day: str) -> str:
        return f"{day}T00:00:00Z"

    updated = max((p.date for p in posts), default="2026-12-06")
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<feed xmlns="http://www.w3.org/2005/Atom">',
        "  <title>Glyph diary</title>",
        "  <subtitle>How each decision in Glyph was made: the options, what was rejected, and what it cost.</subtitle>",
        f'  <link rel="alternate" type="text/html" href="{ORIGIN}/diary/" />',
        f'  <link rel="self" type="application/atom+xml" href="{ORIGIN}/diary/feed.xml" />',
        f"  <id>{ORIGIN}/diary/</id>",
        f"  <updated>{stamp(updated)}</updated>",
        "  <author><name>The Glyph project</name></author>",
    ]
    for p in posts:
        title = html.unescape(re.sub(r"<[^>]+>", "", p.title))
        summary = html.unescape(re.sub(r"<[^>]+>", "", p.description))
        lines += [
            "  <entry>",
            f"    <title>{html.escape(title, quote=False)}</title>",
            f'    <link rel="alternate" type="text/html" href="{ORIGIN}{p.url}" />',
            f"    <id>{ORIGIN}{p.url}</id>",
            f"    <published>{stamp(p.date)}</published>",
            f"    <updated>{stamp(p.date)}</updated>",
            f"    <summary>{html.escape(summary + ' ' + covers_text(p.covers) + '.', quote=False)}</summary>",
            "  </entry>",
        ]
    lines.append("</feed>")
    return "\n".join(lines) + "\n"
