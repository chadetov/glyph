#!/usr/bin/env python3
"""Write site/contributors.json and the contributors' avatars.

The /contributors/ page (site/pages/contributors/index.html) lists everyone
whose work is in Glyph. scripts/site_contributors.py renders it from
site/contributors.json at build time; this script writes that file. It
reads two sources:

  - merged pull requests, through `gh api` (repos/chadetov/glyph/pulls): the
    author's login, each merged PR's number, title and merge date;
  - commit authors on main whose address is a GitHub noreply address
    (`<id>+<login>@users.noreply.github.com` or `<login>@users.noreply...`),
    mapped to the login. This finds work that landed without a PR.

Bots are left out: any login ending in `[bot]`, any account GitHub types as
a bot, and dependabot and github-actions by name. The repository owner is
the maintainer and is listed on its own, not among the contributors. Each
person's display name is the one on their GitHub profile (`gh api
users/<login>`), or the login when the profile has none.

The file holds logins, names, URLs, PR numbers and titles, and dates. It
holds no email address: the noreply address is read only to find the login.

Each avatar is downloaded once from https://github.com/<login>.png?size=96
into site/static/avatars/<login>.<ext>, which build_site.py copies to
web/avatars/. The page serves those files, not GitHub's. An avatar already
on disk is kept; --refresh downloads every one again.

Run it before scripts/build_site.py at each release, so the page and the
release notes name the same people:

    python3 scripts/update_contributors.py             # fetch and write
    python3 scripts/update_contributors.py --refresh   # also re-download avatars
    python3 scripts/update_contributors.py --ref main  # read commits from main, not origin/main

It needs the network and an authenticated `gh`. Python standard library only.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
REPO = "chadetov/glyph"
OWNER = "chadetov"
DATA = ROOT / "site" / "contributors.json"
AVATARS = ROOT / "site" / "static" / "avatars"
AVATAR_URL = "https://github.com/{login}.png?size=96"
BOT_LOGINS = {"dependabot", "github-actions", "dependabot-preview", "renovate"}
LOGIN = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$")
NOREPLY = re.compile(r"^(?:\d+\+)?([A-Za-z0-9-]+)@users\.noreply\.github\.com$", re.I)


class Error(Exception):
    pass


def gh_json(path: str, paginate: bool = False):
    cmd = ["gh", "api", "-H", "Accept: application/vnd.github+json", path]
    if paginate:
        cmd[2:2] = ["--paginate", "--slurp"]
    try:
        out = subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    except FileNotFoundError:
        raise Error("gh is not installed") from None
    except subprocess.CalledProcessError as e:
        raise Error(f"gh api {path} failed: {e.stderr.strip()}") from None
    data = json.loads(out)
    if paginate:
        return [item for page in data for item in page]
    return data


def is_bot(login: str, kind: str = "User") -> bool:
    low = login.lower()
    return kind == "Bot" or low.endswith("[bot]") or low in BOT_LOGINS


def merged_prs() -> dict[str, list[dict]]:
    """Merged PRs by author login (case as GitHub reports it)."""
    by: dict[str, list[dict]] = {}
    for pr in gh_json(f"repos/{REPO}/pulls?state=closed&per_page=100", paginate=True):
        if not pr.get("merged_at"):
            continue
        user = pr.get("user") or {}
        login = user.get("login", "")
        if not login or is_bot(login, user.get("type", "User")):
            continue
        by.setdefault(login, []).append({
            "number": pr["number"],
            "title": pr["title"].strip(),
            "url": pr["html_url"],
            "merged": pr["merged_at"][:10],
        })
    return by


def noreply_commits(ref: str) -> dict[str, list[str]]:
    """Commit dates on `ref` by login, for noreply author addresses."""
    try:
        out = subprocess.run(["git", "-C", str(ROOT), "log", ref, "--format=%ae%x09%as"],
                             check=True, capture_output=True, text=True).stdout
    except subprocess.CalledProcessError as e:
        raise Error(f"git log {ref} failed: {e.stderr.strip()}") from None
    by: dict[str, list[str]] = {}
    for line in out.splitlines():
        addr, _, day = line.partition("\t")
        m = NOREPLY.match(addr.strip())
        if not m or is_bot(m.group(1)):
            continue
        by.setdefault(m.group(1), []).append(day)
    return by


def profile(login: str) -> dict:
    """The person's login, name and profile URL; {} for a bot or a deleted
    account, which the page leaves out."""
    try:
        u = gh_json(f"users/{login}")
    except Error as e:
        if login.lower() == OWNER.lower() or "404" not in str(e):
            raise
        print(f"update_contributors: skipping {login}: {e}", file=sys.stderr)
        return {}
    if u.get("type") == "Bot":
        return {}
    return {"login": u["login"], "name": (u.get("name") or "").strip() or u["login"],
            "url": u["html_url"]}


def image_ext(data: bytes) -> str:
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if data.startswith(b"\xff\xd8\xff"):
        return "jpg"
    if data[:6] in (b"GIF87a", b"GIF89a"):
        return "gif"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp"
    raise Error("the avatar is not a PNG, JPEG, GIF or WebP image")


def avatar(login: str, refresh: bool) -> str:
    """The avatar's path under site/static/, downloading it when needed."""
    stem = login.lower()
    have = sorted(AVATARS.glob(f"{stem}.*"))
    if have and not refresh:
        return f"/avatars/{have[0].name}"
    req = urllib.request.Request(AVATAR_URL.format(login=login),
                                 headers={"User-Agent": "glyph-site-contributors"})
    with urllib.request.urlopen(req, timeout=30) as r:
        data = r.read(2_000_000)
    ext = image_ext(data)
    AVATARS.mkdir(parents=True, exist_ok=True)
    for old in have:
        old.unlink()
    (AVATARS / f"{stem}.{ext}").write_bytes(data)
    return f"/avatars/{stem}.{ext}"


def build(ref: str, refresh: bool) -> dict:
    prs = merged_prs()
    commits = noreply_commits(ref)
    logins: dict[str, str] = {}  # lowercased -> as reported
    for login in [*prs, *commits]:
        if not LOGIN.match(login):
            raise Error(f"unexpected login {login!r}")
        logins.setdefault(login.lower(), login)
    owner = profile(OWNER)
    owner["avatar"] = avatar(owner["login"], refresh)
    people = []
    for low, login in sorted(logins.items()):
        if low == OWNER.lower():
            continue
        p = profile(login)
        if not p:
            continue
        mine = sorted((pr for k, v in prs.items() if k.lower() == low for pr in v),
                      key=lambda pr: pr["number"], reverse=True)
        days = sorted(d for k, v in commits.items() if k.lower() == low for d in v)
        dates = sorted([pr["merged"] for pr in mine] + days)
        p.update({
            "avatar": avatar(p["login"], refresh),
            "merged_prs": len(mine),
            "commits": len(days),
            "first": dates[0],
            "last": dates[-1],
            "prs": mine,
        })
        people.append(p)
    people.sort(key=lambda p: (-p["merged_prs"], -p["commits"], p["first"], p["login"].lower()))
    return {
        "_comment": "Written by scripts/update_contributors.py; do not edit by hand. "
                    "Rendered on /contributors/ by scripts/site_contributors.py.",
        "repo": REPO,
        "maintainer": owner,
        "contributors": people,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--refresh", action="store_true", help="download every avatar again")
    ap.add_argument("--ref", default=None, help="git ref to read commit authors from "
                    "(default: origin/main, else main)")
    args = ap.parse_args()
    ref = args.ref
    if ref is None:
        ok = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--verify", "-q", "origin/main"],
                            capture_output=True).returncode == 0
        ref = "origin/main" if ok else "main"
    try:
        data = build(ref, args.refresh)
    except Error as e:
        print(f"update_contributors: {e}", file=sys.stderr)
        return 1
    DATA.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    people = data["contributors"]
    print(f"{DATA.relative_to(ROOT)}: maintainer {data['maintainer']['login']}, "
          f"{len(people)} contributor(s)")
    for p in people:
        print(f"  {p['login']}: {p['merged_prs']} merged PR(s), {p['commits']} noreply commit(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
