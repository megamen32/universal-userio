"""Exact legacy parseaddr oracle for the supported canonical native subset."""
import importlib.util
import json
from email.utils import parseaddr
from pathlib import Path
import sys
import unittest

ROOT=Path(__file__).resolve().parents[1]
FIXTURE=ROOT/"rust/userio-core/tests/fixtures/himalaya_sender_canonical_v1.json"


class Runtime(unittest.TestCase):
    def test_supported_lexical_forms_match_legacy_display(self):
        fixture=json.loads(FIXTURE.read_text())
        for row in fixture["accepted"]:
            with self.subTest(value=row["input"]):
                self.assertEqual(parseaddr(row["input"])[1] or None,row["expected"])
        # Complex/invalid forms are explicitly outside the native subset.
        self.assertTrue(fixture["unsupported"])
        self.assertFalse(set(fixture["unsupported"]) & {r["input"] for r in fixture["accepted"]})

    def test_html_requires_separate_legacy_visible_lexer(self):
        spec=importlib.util.spec_from_file_location("fixture_gmail_sender",ROOT/"src/universal_userio/channels/gmail.py")
        module=importlib.util.module_from_spec(spec);sys.modules[spec.name]=module
        spec.loader.exec_module(module)
        self.assertEqual(module.html_to_accessible_text("<p>Fixture <b>text</b></p>"),"Fixture text")


if __name__ == "__main__":
    unittest.main()
