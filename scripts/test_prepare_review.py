"""Exercise the local hand-off with synthetic executable bytes only."""
from hashlib import sha256
import json
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import prepare_review


class ReviewKit(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.exe = self.root / "PRIVATE candidate.exe"
        self.exe.write_bytes(b"test bytes, never run")
        self.out = self.root / "review.zip"
        (self.root / "board.json").write_bytes(b"PRIVATE")
        (self.root / "samples.json").write_bytes(b"PRIVATE")

    def test_resources_are_checked_on_the_packed_bytes_and_files_are_reproducible(self):
        original = self.exe.read_bytes()

        def check_copy(path):
            self.assertNotEqual(path, self.exe)
            self.assertEqual(path.read_bytes(), original)
            self.exe.write_bytes(b"later replacement")

        with patch.object(prepare_review.check_release, "main", side_effect=check_copy) as check:
            prepare_review.prepare(self.exe, self.out)
            check.assert_called_once()
            self.exe.write_bytes(original)
            second = self.root / "another.zip"
            prepare_review.prepare(self.exe, second)
            self.assertEqual(second.read_bytes(), self.out.read_bytes())

        with ZipFile(self.out) as archive:
            self.assertIsNone(archive.testzip())
            names = archive.namelist()
            self.assertEqual(len(names), len(set(names)))
            self.assertTrue(all(n.startswith("SmoothDeck-review/") and ".." not in n for n in names))
            self.assertFalse(any(n.endswith(("board.json", "samples.json", ".log", ".pyc")) for n in names))
            self.assertEqual(archive.read("SmoothDeck-review/target/release/smoothdeck.exe"), original)
            expected = {}
            for line in archive.read("SmoothDeck-review/SHA256SUMS").decode().splitlines():
                digest, name = line.split("  ")
                self.assertNotIn(name, expected)
                expected[name] = digest
            actual = {name.removeprefix("SmoothDeck-review/"): sha256(archive.read(name)).hexdigest()
                      for name in names if name != "SmoothDeck-review/SHA256SUMS"}
            self.assertEqual(actual, expected)
            archive.extractall(self.root)
        kit = self.root / "SmoothDeck-review"
        links = re.findall(r"\]\(([^)]+)\)", (kit / "README.md").read_text(encoding="utf8"))
        self.assertTrue(links)
        for link in links:
            self.assertTrue((kit / link).is_file(), link)
        plan = subprocess.check_output([sys.executable, "-B", "scripts/queue_tasks.py",
                                        "review-plan", "--json"], cwd=kit)
        self.assertIn("groups", json.loads(plan))
        result = subprocess.run([sys.executable, "-B", "scripts/review_evidence.py",
                                 "target/release/smoothdeck.exe", "missing"],
                                cwd=kit, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(json.loads(result.stdout)["incomplete"]), 5)
        self.assertFalse((kit / "missing").exists())

    def test_failed_resource_validation_and_existing_destinations_do_not_write(self):
        with patch.object(prepare_review.check_release, "main", side_effect=ValueError("bad PE")):
            with self.assertRaises(ValueError):
                prepare_review.prepare(self.exe, self.out)
        self.assertFalse(self.out.exists())
        self.out.write_bytes(b"user data")
        with patch.object(prepare_review.check_release, "main"):
            with self.assertRaises(FileExistsError):
                prepare_review.prepare(self.exe, self.out)
        self.assertEqual(self.out.read_bytes(), b"user data")
