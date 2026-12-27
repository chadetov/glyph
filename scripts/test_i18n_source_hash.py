#!/usr/bin/env python3
"""Tests for the per-segment English source hash (G862).

A front-matter segment keeps its id, and so its translation, when its English
changes. scripts/i18n_extract.py records the hash of the English the kept
translation was made from as "en_hash", and scripts/check_i18n.py flags the
segment until the translation is redone. Nothing is written to the tree.

    python3 scripts/test_i18n_source_hash.py

Python standard library only.
"""
from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import json  # noqa: E402
import pathlib  # noqa: E402
import shutil  # noqa: E402
import tempfile  # noqa: E402
import unittest  # noqa: E402
from unittest import mock  # noqa: E402

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_i18n  # noqa: E402
import i18n_extract as ex  # noqa: E402
import site_i18n  # noqa: E402

LOC = "es"
PAGE = "start/index"


def seg(sid, en, tr="", **extra):
    return {"id": sid, "kind": sid, "en": en, "tr": tr, **extra}


class Merge(unittest.TestCase):
    def test_a_kept_translation_under_changed_english_records_its_source(self):
        old = [seg("description", "Twelve tools.", "Doce herramientas.")]
        fresh = [{"id": "description", "kind": "description", "en": "Eighteen tools."}]
        out = ex.merge(fresh, old)
        self.assertEqual(out[0]["tr"], "Doce herramientas.")
        self.assertEqual(out[0]["en_hash"], ex.seg_hash("Twelve tools."))
        self.assertEqual(check_i18n.moved_segments(out), out)

    def test_unchanged_english_records_nothing(self):
        old = [seg("title", "Start", "Empezar")]
        out = ex.merge([{"id": "title", "kind": "title", "en": "Start"}], old)
        self.assertNotIn("en_hash", out[0])
        self.assertEqual(check_i18n.moved_segments(out), [])

    def test_a_recorded_source_survives_a_second_change(self):
        old = [seg("title", "Middle", "Viejo", en_hash=ex.seg_hash("First"))]
        out = ex.merge([{"id": "title", "kind": "title", "en": "Last"}], old)
        self.assertEqual(out[0]["en_hash"], ex.seg_hash("First"))

    def test_english_changed_back_is_current_again(self):
        old = [seg("title", "Middle", "Viejo", en_hash=ex.seg_hash("First"))]
        out = ex.merge([{"id": "title", "kind": "title", "en": "First"}], old)
        self.assertNotIn("en_hash", out[0])

    def test_an_empty_translation_records_nothing(self):
        old = [seg("title", "Old", "")]
        out = ex.merge([{"id": "title", "kind": "title", "en": "New"}], old)
        self.assertNotIn("en_hash", out[0])
        self.assertEqual(check_i18n.moved_segments(out), [])


class Check(unittest.TestCase):
    """check_segments on a copy of one real segments file, with the
    description's recorded source made to differ from its English."""

    def run_check(self, strict):
        real = site_i18n.I18N / LOC / f"{PAGE}.segments.json"
        data = json.loads(real.read_text())
        for s in data["segments"]:
            if s["id"] == "description":
                s["en_hash"] = ex.seg_hash(s["en"] + " (before)")
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            i18n = tmp / "site" / "i18n"
            target = i18n / LOC / f"{PAGE}.segments.json"
            target.parent.mkdir(parents=True)
            target.write_text(json.dumps(data, ensure_ascii=False))
            errors, notes = [], []
            with mock.patch.object(site_i18n, "I18N", i18n), mock.patch.object(check_i18n, "ROOT", tmp):
                check_i18n.check_segments(LOC, {}, errors, notes, strict)
            return errors, notes
        finally:
            shutil.rmtree(tmp)

    def test_strict_fails_a_moved_segment(self):
        errors, _ = self.run_check(strict=True)
        moved = [e for e in errors if "'description' was translated from English that has since changed" in e]
        self.assertEqual(len(moved), 1, errors)

    def test_without_strict_it_is_reported(self):
        errors, notes = self.run_check(strict=False)
        self.assertFalse([e for e in errors if "has since changed" in e], errors)
        self.assertEqual(len([n for n in notes if "has since changed" in n]), 1, notes)


if __name__ == "__main__":
    unittest.main()
