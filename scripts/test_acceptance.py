"""Session-local evidence import. Generated records never touch a Windows profile."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import acceptance as ac
from evidence import SUITES
from recovery import fingerprint
from test_benchmark import samples
from test_evidence import event, events, extended
from test_soak import lines

OPENED = 1_779_950_000_000
NOW = OPENED + 3*86_400_000
PIN = "f"*64


class SessionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.exe = self.base / "PRIVATE-sample.exe"
        self.exe.write_bytes(b"synthetic program")
        self.root = self.base / "review"
        self.source = self.base / "PRIVATE-vm"
        self.source.mkdir()
        with patch.object(ac, "now_ms", return_value=OPENED):
            self.plan = ac.initialize(self.exe, self.root, PIN)
        self.clock = patch.object(ac, "now_ms", return_value=NOW)
        self.clock.start()
        self.addCleanup(self.clock.stop)

    def suite(self, group):
        for case in SUITES[group]:
            rows = events(case) if group == "recovery" else extended(case)
            rows[0].update(sha256=fingerprint(self.exe), runtime="windows11", reviewId=self.plan["reviewId"])
            event(rows, "passed").update(sha256=fingerprint(self.exe))
            for row in rows:
                row["utcMs"] = int(OPENED + 1000 + row["seconds"]*1000)
            folder = self.source / case
            folder.mkdir()
            (folder / "observations.jsonl").write_bytes(lines(rows))
            (folder / "board.json").write_text("PRIVATE", encoding="utf8")

    def test_only_known_observations_are_imported_and_verified_again(self):
        for group in SUITES:
            self.suite(group)
            result = ac.collect(self.exe, self.root, group, self.source)
            self.assertTrue(result["ok"], result)
        self.assertFalse(list(self.root.rglob("board.json")))
        with self.assertRaises(ValueError):
            ac.collect(self.exe, self.root, "recovery", self.source)
        status = ac.audit(self.exe, self.root)
        self.assertEqual(set(status["incomplete"]), {"performance", "workspace", "soak", "lifecycle", "manual"})
        self.assertNotIn("PRIVATE", json.dumps(status))
        file = self.root / "checks/session/session/observations.jsonl"
        file.write_bytes(file.read_bytes().replace(b"windows11", b"wine"))
        self.assertIn("session", ac.audit(self.exe, self.root)["incomplete"])
        self.exe.write_bytes(b"another program")
        self.assertFalse(ac.audit(self.exe, self.root)["ok"])

    def test_new_session_needs_fresh_logs_and_rejects_aliases(self):
        with self.assertRaises(FileExistsError):
            ac.initialize(self.exe, self.root, PIN)
        self.suite("session")
        log = self.source / "session/observations.jsonl"
        valid = log.read_bytes()
        for invalid in (valid.replace(self.plan["reviewId"].encode(), b"abc"),
                        valid.replace(str(OPENED + 1000).encode(), b"12345"),
                        valid.replace(b"windows11", b"wine"), valid[:-40], b"x"*1_100_000):
            log.write_bytes(invalid)
            result = ac.collect(self.exe, self.root, "session", self.source)
            self.assertFalse(result["ok"], result)
            self.assertFalse((self.root / "checks/session").exists())
        log.write_bytes(valid)
        try:
            alias = self.base / "sym"
            alias.symlink_to(self.source, target_is_directory=True)
        except (NotImplementedError, OSError):
            return
        self.assertFalse(ac.collect(self.exe, self.root, "session", alias)["ok"])

    @unittest.skipUnless(os.name == "nt", "Windows long/short path API")
    def test_existing_and_new_windows_short_path_components(self):
        import ctypes
        parent = self.base / "testing long names and spaces"
        parent.mkdir()
        path = ctypes.create_unicode_buffer(32768)
        get_short = ctypes.windll.kernel32.GetShortPathNameW
        get_short.argtypes = (ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32)
        self.assertTrue(get_short(str(parent), path, len(path)))
        alias = Path(path.value)
        self.assertEqual(ac.simple_path(alias), parent.resolve(strict=True))
        self.assertEqual(ac.simple_path(alias / "new" / "file"), parent.resolve() / "new" / "file")
        ac.initialize(self.exe, alias / "review-short")
        self.assertTrue((parent / "review-short" / "acceptance.json").is_file())

    def test_default_performance_protocol_and_window_required(self):
        data = samples(self.exe.read_bytes())
        def iso(offset):
            return datetime.fromtimestamp((OPENED+offset)/1000, timezone.utc).isoformat()
        data.update(reviewId=self.plan["reviewId"], runtime="windows11",
                    capturedUtc=iso(1000), finishedUtc=iso(401000))
        path = self.source / "samples.json"
        for field, bad in (("finishedUtc", iso(50_000)), ("runtime", "wine"),
                           ("idleSeconds", 30), ("reviewId", ""), ("capturedUtc", iso(-2000))):
            path.write_text(json.dumps(dict(data, **{field: bad})), encoding="utf8")
            self.assertFalse(ac.collect(self.exe, self.root, "performance", self.source)["ok"])
        path.write_text(json.dumps(data), encoding="utf8")
        self.assertTrue(ac.collect(self.exe, self.root, "performance", self.source)["ok"])

    def test_manual_items_cannot_be_preapproved_replayed_or_overwritten(self):
        self.assertEqual(ac.audit(self.exe, self.root)["groups"]["manual"]["pending"], list(ac.MANUAL))
        key = next(iter(ac.MANUAL))
        evidence = self.source / "observation.txt"
        evidence.write_text("Synthetic PRIVATE evidence", encoding="utf8")
        ac.record(self.exe, self.root, key, "pass", "tester", 22631, "PRIVATE reviewed", evidence)
        self.assertNotIn(key, ac.audit(self.exe, self.root)["groups"]["manual"]["pending"])
        with self.assertRaises(FileExistsError):
            ac.record(self.exe, self.root, key, "pass", "tester", 22631, "changed", evidence)
        log = self.root / "manual" / (key + ".json")
        data = json.loads(log.read_bytes())
        for field, value in [("passed", 1), ("reviewId", "wrong"), ("tester", " "), ("observedMs", NOW+8640000)]:
            log.write_text(json.dumps(dict(data, **{field: value})), encoding="utf8")
            result = ac.audit(self.exe, self.root)
            self.assertIn(key, result["groups"]["manual"]["pending"])
            self.assertNotIn("PRIVATE", json.dumps(result))
