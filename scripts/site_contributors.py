"""The /contributors/ page's generated blocks.

scripts/update_contributors.py writes site/contributors.json (merged pull
request authors and noreply commit authors, with their avatars under
site/static/avatars/). scripts/build_site.py calls expand() on every page
body, which fills two placeholders from that file:

  {{contributors:maintainer}}  the maintainer's card
  {{contributors:grid}}        one card per contributor, most merged PRs
                               first, or a line saying none have merged yet

A card shows the avatar (served from the site, never hotlinked), the name
linking to the GitHub profile, the merged PR count, and links to the PRs:
the three newest in view, the rest behind a "N more" disclosure.

Python standard library only.
"""
from __future__ import annotations

import datetime
import html
import json
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
DATA = ROOT / "site" / "contributors.json"
STATIC = ROOT / "site" / "static"
SHOWN = 3


class ContributorsError(Exception):
    pass


def load(path: pathlib.Path = DATA) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise ContributorsError(f"{path.relative_to(ROOT)} is missing; "
                                "run python3 scripts/update_contributors.py") from None


def month(iso: str) -> str:
    d = datetime.date.fromisoformat(iso)
    return f"{d.strftime('%B')} {d.year}"


def plural(n: int, one: str, many: str) -> str:
    return f"{n} {one if n == 1 else many}"


def face(p: dict, where: str, lazy: bool = True) -> str:
    src = p["avatar"]
    if not (STATIC / src.lstrip("/")).is_file():
        raise ContributorsError(f"{where}: avatar {src} for {p['login']} is not under site/static/; "
                                "run python3 scripts/update_contributors.py")
    login = html.escape(p["login"])
    return (f'<img class="person-avatar" src="{html.escape(src)}" width="64" height="64" '
            f'{"loading=\"lazy\" " if lazy else ""}decoding="async" alt="{login}&#39;s GitHub avatar" />')


def who(p: dict) -> str:
    name, login = html.escape(p["name"]), html.escape(p["login"])
    handle = "" if p["name"] == p["login"] else f'<span class="person-login">@{login}</span>'
    return (f'<a class="person-name" href="{html.escape(p["url"])}">{name}</a>{handle}')


def pr_item(pr: dict) -> str:
    return (f'<li><a class="pr-link" href="{html.escape(pr["url"])}"><span class="pr-num">#{pr["number"]}</span> '
            f'{html.escape(pr["title"])}</a></li>')


def card(p: dict, where: str) -> str:
    n, c = p["merged_prs"], p["commits"]
    counts = []
    if n:
        counts.append(plural(n, "merged pull request", "merged pull requests"))
    if c and not n:
        counts.append(plural(c, "commit", "commits"))
    since = month(p["first"])
    span = f"since {since}" if month(p["last"]) != since else f"in {since}"
    out = [f'          <li class="person">',
           f'            {face(p, where)}',
           f'            <div class="person-body">',
           f'              <p class="person-head">{who(p)}</p>',
           f'              <p class="person-meta"><span class="num">{", ".join(counts)}</span> {span}</p>']
    prs = p["prs"]
    if prs:
        out.append('              <ul class="person-prs">')
        out += [f"                {pr_item(pr)}" for pr in prs[:SHOWN]]
        out.append("              </ul>")
        if len(prs) > SHOWN:
            out.append(f'              <details class="person-more"><summary>{len(prs) - SHOWN} more</summary>')
            out.append('              <ul class="person-prs">')
            out += [f"                {pr_item(pr)}" for pr in prs[SHOWN:]]
            out.append("              </ul></details>")
    out += ["            </div>", "          </li>"]
    return "\n".join(out)


def maintainer(data: dict, where: str) -> str:
    m = data["maintainer"]
    repo = html.escape(data["repo"])
    return "\n".join([
        '        <div class="person person-lead">',
        f"          {face(m, where, lazy=False)}",
        '          <div class="person-body">',
        f'            <p class="person-head">{who(m)}</p>',
        '            <p class="person-meta">Project lead: language design, compiler, releases. '
        f'<a href="https://github.com/{repo}/commits/main">Commit history</a></p>',
        "          </div>",
        "        </div>",
    ]) + "\n"


def grid(data: dict, where: str) -> str:
    people = data["contributors"]
    if not people:
        return ('        <p class="person-empty">No outside pull request has merged yet. '
                'The first one to merge puts its author here.</p>\n')
    cards = "\n".join(card(p, where) for p in people)
    return f'        <ul class="person-grid">\n{cards}\n        </ul>\n'


def expand(body: str, where: str) -> str:
    if "{{contributors:" not in body:
        return body
    data = load()
    blocks = {"maintainer": maintainer, "grid": grid}

    def sub(m: re.Match) -> str:
        name = m.group(1)
        if name not in blocks:
            raise ContributorsError(f"{where}: unknown placeholder {{{{contributors:{name}}}}}")
        return blocks[name](data, where)
    # A placeholder sits alone on its line; the block brings its own indent and newline.
    return re.sub(r"[ \t]*\{\{contributors:([a-z]+)\}\}\n?", sub, body)
