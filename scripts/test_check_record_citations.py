#!/usr/bin/env python3
"""Tests for scripts/check_record_citations.py.

Each test builds a small tree in a temporary folder and runs the gate's scan
over it, so the real tree is never written to. The last test runs the scan on
the real tree, which must be clean.

    python3 scripts/test_check_record_citations.py

Python standard library only.
"""
from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import pathlib  # noqa: E402
import tempfile  # noqa: E402
import unittest  # noqa: E402

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_record_citations as gate  # noqa: E402


def tree(files: dict[str, str]) -> pathlib.Path:
    root = pathlib.Path(tempfile.mkdtemp())
    for rel, text in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    return root


class RecordCitations(unittest.TestCase):
    def test_a_site_page_citing_a_record_is_refused(self):
        root = tree({"site/pages/diary/x/index.html": "<p>As record 254 ruled, ...</p>\n"})
        self.assertEqual(gate.scan(root), ["site/pages/diary/x/index.html:1: `record 254`"])

    def test_the_guide_and_the_explain_catalogue_are_read(self):
        root = tree({
            "AGENTS.md": "fine\nsee Records 12 and 13\n",
            "docs/error-codes.md": "## E0204\nrecord 7 says so\n",
        })
        self.assertEqual(gate.scan(root), ["AGENTS.md:2: `Records 12`", "docs/error-codes.md:2: `record 7`"])

    def test_only_the_spec_titles_are_read(self):
        spec = ("- **D9. A title (G1, record 300).** The body may cite record 301.\n"
                "  A continuation line citing record 302.\n")
        root = tree({"docs/language/spec.md": spec})
        self.assertEqual(gate.scan(root), ["docs/language/spec.md:1: `record 300` in the title of D9"])

    def test_a_rust_string_is_refused_and_a_comment_is_not(self):
        src = (
            "// record 1 in a line comment\n"
            "/* record 2 in a block comment */\n"
            "fn help() -> &'static str {\n"
            "    let c = 'r';\n"
            "    \"see record 3 for why\"\n"
            "}\n"
            "const D: &str = r#\"a raw \"string\" citing record 4\"#;\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    const T: &str = \"record 5 in a test\";\n"
            "}\n"
        )
        root = tree({"glyph-compiler/crates/glyph-x/src/lib.rs": src})
        self.assertEqual(gate.scan(root), [
            "glyph-compiler/crates/glyph-x/src/lib.rs:5: `record 3` in a string literal",
            "glyph-compiler/crates/glyph-x/src/lib.rs:7: `record 4` in a string literal",
        ])

    def test_the_ledger_and_the_roadmap_are_exempt(self):
        root = tree({
            "docs/dogfooding-gaps.md": "record 254 ruled\n",
            "docs/roadmap/releases.md": "records 344 and 352\n",
        })
        self.assertEqual(gate.scan(root), [])

    def test_the_public_docs_are_read_and_a_line_break_does_not_hide_a_citation(self):
        root = tree({
            "docs/language/inference.md": "Unit tests and record\n254's probes hold it.\n",
            "docs/guide/cookbook.md": "As records 12 and 13 say.\n",
            "docs/reference/stdlib.md": "(decision record 154)\n",
            "docs/README.md": "see record 9\n",
        })
        self.assertEqual(gate.scan(root), [
            "docs/README.md:1: `record 9`",
            "docs/guide/cookbook.md:1: `records 12`",
            "docs/reference/stdlib.md:1: `record 154`",
            "docs/language/inference.md:1: `record 254`",
        ])

    def test_the_decision_history_is_exempt(self):
        root = tree({
            "docs/implementation-plan.md": "record 10\n",
            "docs/open-questions.md": "record 11\n",
            "docs/roadmap/overview.md": "record 12\n",
            "archive/old.md": "record 13\n",
        })
        self.assertEqual(gate.scan(root), [])

    def test_a_blank_line_or_a_version_after_record_is_not_a_citation(self):
        root = tree({"site/pages/a.md": "comments document a record\n\n0.1.38: the file\na record 0.1.38 shipped\n"})
        self.assertEqual(gate.scan(root), [])

    def test_a_record_type_is_not_a_citation(self):
        root = tree({"site/pages/a.html": "<p>a record with 3 fields, record types, record.get</p>\n"})
        self.assertEqual(gate.scan(root), [])

    def test_the_real_tree_is_clean(self):
        self.assertEqual(gate.scan(), [])


if __name__ == "__main__":
    unittest.main()
