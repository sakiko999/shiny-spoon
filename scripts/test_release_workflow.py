"""Regression checks for the read-only build and artifact hand-off."""
from pathlib import Path
import unittest


class ReleaseWorkflow(unittest.TestCase):
    def test_build_remains_read_only_and_keeps_both_platforms(self):
        workflow = Path(".github/workflows/build.yml").read_text(encoding="utf8")
        for required in ("workflow_dispatch:", "tags: ['v*']", "contents: read",
                         "persist-credentials: false", "ubuntu-latest", "windows-latest",
                         "python scripts/verify.py", "smoothdeck-windows-x64",
                         "target/release/smoothdeck.exe.sha256"):
            self.assertIn(required, workflow)
        for blocked in ("contents: write", "gh release", "--clobber", "secrets.", "write-all"):
            self.assertNotIn(blocked, workflow)
