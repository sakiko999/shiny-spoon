"""License changes require review before a Windows build can ship."""
from pathlib import Path
import tempfile
import unittest

from check_notices import notices


class NoticeTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.crate = dict(name="example", version="7.0", license="MIT", source="registry",
                          manifest_path=str(self.root / "Cargo.toml"))
        self.mit = self.root / "license-MIT"

    def test_rejects_unreviewed_and_incomplete_dependencies(self):
        for terms in (None, "New terms", "MIT", "MIT AND New-Exception"):
            with self.subTest(terms=terms), self.assertRaises(ValueError):
                notices([dict(self.crate, license=terms)])
        self.mit.write_text("permission missing", encoding="utf8")
        with self.assertRaises(ValueError):
            notices([self.crate])

    def test_deduplicates_licenses_but_retains_names_and_additional_terms(self):
        self.mit.write_text("Permission is hereby granted for both\n", encoding="utf8")
        (self.root / "LICENSE-UNICODE").write_text("Unicode permission", encoding="utf8")
        other = dict(self.crate, name="letters", license="(MIT OR Apache-2.0) AND Unicode-3.0")
        result = notices([self.crate, other])
        self.assertEqual(result, notices([other, self.crate]))
        self.assertIn("example 7.0 (MIT)", result)
        self.assertIn("letters 7.0 (MIT)", result)
        self.assertIn("letters 7.0 (Unicode-3.0)", result)
        self.assertIn("Unicode permission", result)
        self.assertEqual(result.count("Permission is hereby granted"), 1)
