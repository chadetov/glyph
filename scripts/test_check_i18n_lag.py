#!/usr/bin/env python3
"""Tests for the translation lag rule in scripts/check_i18n.py.

Each test runs check_i18n.check() on the real tree for one locale, with one
English page made to look changed (its hash, and for some tests its body),
and with the release list and the "behind" entries of site/lastmod.json
given by the test. Nothing is written.

    python3 scripts/test_check_i18n_lag.py

Python standard library only.
"""
from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import pathlib  # noqa: E402
import unittest  # noqa: E402
from unittest import mock  # noqa: E402

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_site  # noqa: E402
import check_i18n  # noqa: E402
import site_i18n  # noqa: E402

LOC = "es"
ENGLISH = site_i18n.PAGES / "start" / "index.html"
TRANSLATED = site_i18n.I18N / LOC / "start" / "index.html"
URL = build_site.translated_url(ENGLISH, LOC)
WHERE = str(TRANSLATED.relative_to(site_i18n.ROOT))
VERSIONS = ["0.1.230", "0.1.231", "0.1.232", "0.1.233", "0.1.234", "0.1.235"]
CURRENT = VERSIONS[-1]
REAL_HASH = site_i18n.english_hash
REAL_PARSE_PAGE = build_site.parse_page
REAL_PARSE_FRONT = build_site.parse_front


def run(*, english_moved=True, new_paragraph=False, since=None, strict=False,
        page_hash=None, edit_translation=None):
    """check() for LOC with the English start page changed. `since` is the
    version recorded in the ledger (None: no entry yet). Returns (errors,
    notes) about the start page only."""
    def english_hash(path):
        if english_moved and pathlib.Path(path) == ENGLISH:
            return "f" * 16
        return REAL_HASH(path)

    def parse_page(path, *a, **kw):
        fm, body = REAL_PARSE_PAGE(path, *a, **kw)
        if new_paragraph and pathlib.Path(path) == ENGLISH:
            body = body.replace("<p>", "<p>A new paragraph.</p>\n        <p>", 1)
        return fm, body

    def parse_front(path, *a, **kw):
        fm, body = REAL_PARSE_FRONT(path, *a, **kw)
        if edit_translation and pathlib.Path(path) == TRANSLATED:
            body = edit_translation(body)
        return fm, body

    source_hash = REAL_PARSE_FRONT(TRANSLATED, site_i18n.TRANSLATION_KEYS)[0]["source_hash"]
    ledger = {}
    if since is not None:
        ledger[URL] = {"since": since, "from": source_hash,
                       "page": page_hash or REAL_HASH(TRANSLATED)}
    errors, notes = [], []
    with mock.patch.object(site_i18n, "english_hash", english_hash), \
            mock.patch.object(build_site, "parse_page", parse_page), \
            mock.patch.object(build_site, "parse_front", parse_front), \
            mock.patch.object(check_i18n, "behind_ledger", lambda: ledger), \
            mock.patch.object(check_i18n, "release_versions", lambda: (VERSIONS, CURRENT)):
        check_i18n.check(errors, notes, [LOC], strict)
    mine = lambda xs: [x for x in xs if WHERE in x]  # noqa: E731
    return mine(errors), mine(notes)


class Lag(unittest.TestCase):
    def test_unchanged_tree_passes(self):
        errors, notes = run(english_moved=False)
        self.assertEqual(errors, [])
        self.assertEqual(notes, [])

    def test_changed_in_current_release_warns(self):
        errors, notes = run(since=CURRENT)
        self.assertEqual(errors, [])
        self.assertTrue(any("0 releases ago" in n for n in notes), notes)

    def test_changed_and_not_yet_recorded_warns(self):
        errors, notes = run(since=None)
        self.assertEqual(errors, [])
        self.assertTrue(any(f"changed in {CURRENT}" in n for n in notes), notes)

    def test_changed_two_releases_ago_warns(self):
        errors, notes = run(since=VERSIONS[-3])
        self.assertEqual(errors, [])
        self.assertTrue(any("2 releases ago" in n for n in notes), notes)

    def test_changed_three_releases_ago_fails(self):
        errors, _ = run(since=VERSIONS[-4])
        self.assertTrue(any("3 releases ago" in e and "more than 2 releases" in e for e in errors), errors)

    def test_structure_change_in_english_is_a_note_within_the_window(self):
        errors, notes = run(since=VERSIONS[-2], new_paragraph=True)
        self.assertEqual(errors, [])
        self.assertTrue(any("structure differs from English" in n for n in notes), notes)

    def test_structure_change_in_english_fails_outside_the_window(self):
        errors, _ = run(since=VERSIONS[-4], new_paragraph=True)
        self.assertTrue(any("structure differs from English" in e for e in errors), errors)

    def test_strict_fails_on_any_lag(self):
        errors, _ = run(since=CURRENT, strict=True)
        self.assertTrue(any("--strict" in e for e in errors), errors)

    def test_strict_passes_when_current(self):
        errors, _ = run(english_moved=False, strict=True)
        self.assertEqual(errors, [])


class Structure(unittest.TestCase):
    """Breakage in the translation itself fails at once, lag or not."""

    def test_changed_code_block_fails_on_a_current_page(self):
        errors, _ = run(english_moved=False,
                        edit_translation=lambda b: b.replace("</pre>", "x</pre>", 1))
        self.assertTrue(any("<pre> block differs" in e for e in errors), errors)

    def test_changed_placeholder_fails_on_a_current_page(self):
        errors, _ = run(english_moved=False,
                        edit_translation=lambda b: b + "\n{{icon:arrow}}{{catches:table}}")
        self.assertTrue(any("generated blocks differ" in e for e in errors), errors)

    def test_unbalanced_tags_fail_on_a_lagging_page(self):
        errors, _ = run(since=CURRENT, edit_translation=lambda b: b.replace("</p>", "", 1))
        self.assertTrue(any("not well-formed" in e for e in errors), errors)

    def test_page_edited_while_behind_fails(self):
        errors, _ = run(since=CURRENT, page_hash="0" * 16)
        self.assertTrue(any("changed while behind" in e for e in errors), errors)


class Counting(unittest.TestCase):
    def test_releases_after(self):
        self.assertEqual(check_i18n.releases_after("0.1.235", VERSIONS, "0.1.235"), 0)
        self.assertEqual(check_i18n.releases_after("0.1.233", VERSIONS, "0.1.235"), 2)
        self.assertEqual(check_i18n.releases_after("0.1.232", VERSIONS, "0.1.235"), 3)
        # a recorded version that never got a release page still counts from where it sits
        self.assertEqual(check_i18n.releases_after("0.1.232", ["0.1.231", "0.1.233", "0.1.235"], "0.1.235"), 2)

    def test_release_versions_include_cargo(self):
        versions, current = check_i18n.release_versions()
        self.assertEqual(current, build_site.workspace_version())
        self.assertIn(current, versions)
        self.assertEqual(versions[-1], current)


if __name__ == "__main__":
    unittest.main()
