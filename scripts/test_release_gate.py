"""Check the publication boundary with non-executable fixtures only. No signing or publishing."""
import json
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import acceptance as ac
import build_provenance as bp
import release_gate as gate
from test_provenance import artifact, origin, COMMIT, RUN
from test_release_image import image

PIN = "ab"*32
STABLE = "1.0.0"
OPENED = 1_750_000_000_000
NOW = 1_750_123_456_000


class ReleaseGate(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.exe = self.root / "smoothdeck.exe"
        self.exe.write_bytes(image(True))
        self.source = self.root / "download"
        self.source.mkdir()
        self.session = self.root / "evidence"
        self.approval = self.root / "private-approval.json"
        self.package = self.root / "release.zip"
        for obj, name, result in ((gate, "project_version", STABLE), (ac, "project_version", STABLE),
                                  (bp, "project_version", STABLE), (bp, "clean_revision", COMMIT),
                                  (ac, "now_ms", NOW)):
            patcher = patch.object(obj, name, return_value=result)
            patcher.start()
            self.addCleanup(patcher.stop)
        with patch.object(ac, "now_ms", return_value=OPENED):
            ac.initialize(self.exe, self.session, PIN)
        self.archive = artifact(image())
        _, record = bp.verify_archive(self.archive, bp.verify_run(RUN, COMMIT, *origin(self.archive)))
        self.artifact_hash = record["artifactSha256"]
        ac.new_document(self.source / "BUILD.json", record)
        (self.source / "github-artifact.zip").write_bytes(self.archive)

    def inspect(self, **kwargs):
        options = dict(session=self.session, publisher=PIN, original=self.source,
                       archive_digest=self.artifact_hash, approval=self.approval)
        options.update(kwargs)
        return gate.evaluate(self.exe, **options)

    def fixture_checks(self):
        for obj, name, value in [(gate, "roadmap_ready", True), (gate, "verify_resources", True), (gate, "verify_signature", True),
                                 (ac, "audit", dict(ok=True, incomplete=[], latestMs=NOW-60000,
                                                   evidenceSha256="8"*64, sha256=ac.fingerprint(self.exe)))]:
            patcher = patch.object(obj, name, return_value=value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def authorize_fixture(self):
        candidate = self.inspect()
        self.assertFalse(candidate.report["ok"])
        self.assertEqual(candidate.report["incomplete"], ["approval"])
        request = candidate.template
        self.assertEqual(request["decision"], "pending")
        self.assertFalse(request["approvedBy"])
        request.update(decision="approved", approvedBy="PRIVATE-reviewer")
        from datetime import datetime, timezone
        request["approvedUtc"] = datetime.fromtimestamp((NOW-1000)/1000, timezone.utc).isoformat()
        ac.new_document(self.approval, request)

    def test_unsigned_prerelease_and_missing_evidence_can_never_be_packaged(self):
        self.exe.write_bytes(image())
        with patch.object(gate, "project_version", return_value="1.0.0-rc.1"):
            result = self.inspect()
        self.assertFalse(result.report["ok"])
        self.assertTrue(set(("version", "signature", "acceptance", "origin", "approval")) <=
                        set(result.report["incomplete"]))
        self.assertIsNone(result.template)
        with self.assertRaises(ValueError):
            result.write_package(self.package)
        self.assertFalse(self.package.exists())

    def test_template_is_not_approval_and_checked_zip_has_no_evidence_or_unsigned_exe(self):
        self.fixture_checks()
        self.authorize_fixture()
        result = self.inspect()
        self.assertTrue(result.report["ok"], result.report)
        result.write_package(self.package)
        with ZipFile(self.package) as z:
            self.assertEqual(z.read("SmoothDeck/target/release/smoothdeck.exe"), self.exe.read_bytes())
            self.assertIn("SmoothDeck/docs/licenses/Dependencies.txt", z.namelist())
            for link in re.findall(rb"\]\(([^)]+)\)", z.read("SmoothDeck/README.md")):
                self.assertIn("SmoothDeck/" + link.decode("ascii"), z.namelist())
            for link in re.findall(rb"\]\(([^)]+)\)", gate.source("packaging/README.md")):
                self.assertTrue((gate.ac.ROOT / "packaging" / link.decode("ascii")).is_file())
            self.assertFalse(any("observations" in n or "approval" in n for n in z.namelist()))
            self.assertNotIn(b"PRIVATE-reviewer", b"".join(z.read(n) for n in z.namelist()))
        with self.assertRaises(FileExistsError):
            result.write_package(self.package)

    def test_every_approval_field_binds_the_measurement_and_clean_source(self):
        self.fixture_checks()
        self.authorize_fixture()
        approval = ac.read_json(self.approval)
        for field, value in [("approvedBy", ""), ("decision", "pending"), ("schema", True),
                             ("approvedUtc", "2020-01-01T00:00:00Z"), ("evidenceSha256", "0"*64),
                             ("sha256", "2"*64), ("filesSha256", "6"*64), ("version", "1.0.1"),
                             ("revision", "b"*40), ("publisherSha256", "4"*64)]:
            self.approval.write_text(json.dumps(dict(approval, **{field: value})), encoding="utf8")
            with self.subTest(field=field):
                self.assertFalse(self.inspect().report["ok"])
        self.approval.write_text(json.dumps(approval), encoding="utf8")
        for bad in [dict(archive_digest="0"*64), dict(publisher="9"*64), dict(original=None)]:
            self.assertFalse(self.inspect(**bad).report["ok"])
        with patch.object(bp, "clean_revision", return_value="0"*40):
            self.assertIn("origin", self.inspect().report["incomplete"])
        self.exe.write_bytes(image(True).replace(b"MZ", b"XX"))
        self.assertFalse(self.inspect().report["ok"])

    def test_approval_does_not_survive_changed_binaries_workflow_observations_or_tasks(self):
        self.fixture_checks()
        self.authorize_fixture()
        with patch.object(ac, "audit", return_value=dict(ok=True, incomplete=[], latestMs=NOW,
                          evidenceSha256="8"*64, sha256=ac.fingerprint(self.exe))):
            self.assertEqual(["approval"], self.inspect().report["incomplete"])
        with patch.object(gate, "roadmap_ready", return_value=False):
            self.assertIn("roadmap", self.inspect().report["incomplete"])
        archive_path = self.source / "github-artifact.zip"
        archive_path.write_bytes(self.archive+b"\0")
        self.assertIn("origin", self.inspect().report["incomplete"])
        archive_path.write_bytes(self.archive)
        # The signature fixture check is still stubbed. Matching PE metadata
        # alone must not allow even a single changed program byte.
        program = bytearray(self.exe.read_bytes())
        program[810] ^= 1
        self.exe.write_bytes(program)
        self.assertIn("origin", self.inspect().report["incomplete"])

    def test_roadmap_must_be_reviewed_before_stable_approval(self):
        tasks = json.loads(gate.source(".agent/tasks.json"))
        for t in tasks:
            t.update(status="review" if t["milestone"] == "1.0" else "done", evidence="fixture")
        final = next(t for t in tasks if t["id"] == "RELEASE-001")
        self.assertTrue(gate.roadmap_ready(json.dumps(tasks).encode()))
        final["status"] = "blocked"
        self.assertFalse(gate.roadmap_ready(json.dumps(tasks).encode()))
        final["status"] = "review"
        for t in tasks:
            t.update(status="review", evidence="fixture")
        self.assertFalse(gate.roadmap_ready(json.dumps(tasks).encode()))

    def test_manager_check_is_read_only_and_validates_full_identity(self):
        identity = dict(sha256="4"*64, version=STABLE, publisher=PIN)
        with patch.object(gate, "current_runtime", return_value="windows11"), \
             patch.object(gate.shutil, "which", return_value="ps"), \
             patch.object(gate, "run_manager", return_value={"current": identity}) as cmd:
            self.assertTrue(gate.verify_signature(self.exe, identity["sha256"], STABLE, PIN))
            cmd.assert_called_once_with("ps", PIN, "Check", (self.exe, identity["sha256"]))
            self.assertFalse(gate.verify_signature(self.exe, identity["sha256"], "1.0.1", PIN))
            self.assertFalse(gate.verify_signature(self.exe, "7"*64, STABLE, PIN))
            self.assertFalse(gate.verify_signature(self.exe, identity["sha256"], STABLE, "9"*64))
            with patch.object(gate, "current_runtime", return_value="wine"):
                with self.assertRaises(ValueError):
                    gate.verify_signature(self.exe, identity["sha256"], STABLE, PIN)
