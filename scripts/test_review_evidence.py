"""Read-only end-to-end evidence tests with a non-executable byte fixture."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from review_evidence import review
from evidence import SUITES
from recovery import fingerprint
from test_benchmark import samples
from test_evidence import event, events, extended


class EvidenceReview(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="PRIVATE-observations-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.exe = self.root / "fake.exe"
        self.exe.write_bytes(b"PRIVATE-program")
        digest = fingerprint(self.exe)
        for suite, cases in SUITES.items():
            for case in cases:
                rows = events(case) if suite == "recovery" else extended(case)
                rows[0].update(run=f"PRIVATE-run-{suite}", sha256=digest)
                event(rows, "passed").update(sha256=digest)
                folder = self.root / case
                folder.mkdir()
                (folder / "observations.jsonl").write_text(
                    "".join(json.dumps(row) + "\n" for row in rows), encoding="utf8")
        data = samples(self.exe.read_bytes())
        (self.root / "samples.json").write_text(json.dumps(data), encoding="utf8")

    def audit(self, **options):
        def files():
            return {path: (path.stat().st_mtime_ns, path.read_bytes())
                    for path in self.root.rglob("*") if path.is_file()}
        before = files()
        with patch("subprocess.Popen", side_effect=AssertionError("review launched a process")):
            result = review(self.exe, self.root, **options)
        self.assertEqual(files(), before)
        self.assertNotIn("PRIVATE", json.dumps(result))
        return result

    def test_complete_logs_or_independent_directories_can_be_checked_without_execution(self):
        result = self.audit()
        self.assertTrue(result["ok"])
        self.assertEqual(result["sha256"], fingerprint(self.exe))
        self.assertEqual(result["windowsBuilds"], [22631])
        self.assertEqual(result["incomplete"], [])
        self.assertEqual(sum(len(s["cases"]) for s in result["suites"].values()), 10)
        separate = self.root / "other"
        separate.mkdir()
        (self.root / "session").rename(separate / "session")
        samples_path = separate / "raw.json"
        (self.root / "samples.json").rename(samples_path)
        missing = self.audit()
        self.assertFalse(missing["ok"])
        self.assertEqual(set(missing["incomplete"]), {"session", "performance"})
        self.assertEqual(self.audit(roots={"session": separate}, samples=samples_path), result)

    def test_one_wrong_executable_or_truncated_case_prevents_a_complete_report(self):
        path = self.root / "shortcut" / "observations.jsonl"
        path.write_text(path.read_text(encoding="utf8").replace(fingerprint(self.exe), "b"*64),
                        encoding="utf8")
        (self.root / "display" / "observations.jsonl").write_bytes(b"{PRIVATE")
        result = self.audit()
        self.assertFalse(result["ok"])
        self.assertEqual(set(result["incomplete"]), {"display", "shortcut"})
        self.assertTrue(result["suites"]["recovery"]["ok"])
        self.assertTrue(result["performance"]["ok"])

    def test_warmup_and_swapped_binaries_fail_and_leave_other_findings_visible(self):
        data = samples(self.exe.read_bytes())
        data.update(rounds=1, idleSeconds=5, runs=data["runs"][:1])
        (self.root / "samples.json").write_text(json.dumps(data), encoding="utf8")
        result = self.audit()
        self.assertFalse(result["ok"])
        self.assertEqual(result["incomplete"], ["performance"])
        self.assertFalse(result["performance"]["ok"])
        self.exe.write_bytes(b"changed")
        self.assertEqual(set(self.audit()["incomplete"]), {*SUITES, "performance"})
        self.exe.unlink()
        self.assertFalse(self.audit()["ok"])

    def test_mixed_os_builds_are_visible_and_missing_data_has_no_false_success(self):
        path = self.root / "session" / "observations.jsonl"
        path.write_text(path.read_text(encoding="utf8").replace('"build": 22631', '"build": 26100'),
                        encoding="utf8")
        result = self.audit()
        self.assertEqual(result["windowsBuilds"], [22631, 26100])
        self.assertFalse(result["sameWindowsBuild"])
        for path in self.root.glob("*/observations.jsonl"):
            path.unlink()
        (self.root / "samples.json").unlink()
        result = self.audit()
        self.assertFalse(result["ok"])
        self.assertEqual(set(result["incomplete"]), {*SUITES, "performance"})
        self.assertFalse(result["sameWindowsBuild"])
