"""Synthetic logs only. No Explorer, processes, or credentials are needed."""
from copy import deepcopy
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from unittest.mock import Mock, patch

from evidence import audit, check_case
from recovery import CASES, Case, expected_journal, fingerprint
from test_recovery import fixture


def events(name, digest="a" * 64):
    baseline = fixture()
    trial = name == "trial"
    active = deepcopy(baseline)
    if not trial:
        active["appbar"] = 1
        active["taskbars"]["main"]["visible"] = False
    running = dict(shell=active, processes=[3] if trial else [3, 5], hosts=[3], journal=not trial)
    clean = dict(shell=baseline, processes=[], hosts=[], journal=False)
    log = []

    def add(phase, **values):
        log.append(dict(phase=phase, seconds=len(log) + (65 if name == "stable-crash" and
                        len(log) >= 3 else 0), **values))

    add("before", version=1, case=name, run="synthetic", build=22631, sha256=digest, shell=baseline)
    add("active", saved=None if trial else expected_journal(baseline), **running)
    add("isolated", **running)
    if name == "stable-crash":
        add("stable", **running)
    if name in ("early-crash", "stable-crash", "tree"):
        add("fault", tree=name == "tree")
    add("process-exit", code={"early-crash": 101, "stable-crash": 101, "tree": 1}.get(name, 0))
    add("recovered-before-cleanup", **clean)
    add("idempotence-1", **clean)
    add("idempotence-2", **clean)
    add("passed", sha256=digest)
    return deepcopy(log)


def event(log, phase):
    return next(item for item in log if item["phase"] == phase)


class EvidenceTests(unittest.TestCase):
    def test_six_recovery_scenarios_require_every_phase_in_order(self):
        for name in CASES:
            rows = events(name)
            self.assertEqual(check_case(name, rows, "a" * 64), 22631)
            for index, row in enumerate(rows):
                with self.subTest(case=name, missing=row["phase"]), self.assertRaises(ValueError):
                    check_case(name, rows[:index] + rows[index + 1:], "a" * 64)
            for bad in (rows + [dict(phase="failed")], rows[::-1], rows + rows[-1:]):
                with self.assertRaises(ValueError):
                    check_case(name, bad, "a" * 64)

    def test_mixed_builds_false_success_and_incomplete_restore_are_rejected(self):
        for name, phase, changes in (
            ("trial", "before", dict(case="quit")),
            ("trial", "before", dict(build=19045)),
            ("trial", "before", dict(sha256="b" * 64)),
            ("quit", "passed", dict(sha256="b" * 64)),
            ("trial", "active", dict(journal=True)),
            ("trial", "isolated", dict(processes=[3, 4])),
            ("restore", "active", dict(saved={})),
            ("quit", "active", dict(shell=fixture())),
            ("quit", "active", dict(hosts=[])),
            ("quit", "isolated", dict(hosts=[5])),
            ("quit", "process-exit", dict(code=1)),
            ("early-crash", "process-exit", dict(code=0)),
            ("early-crash", "fault", dict(seconds=60)),
            ("stable-crash", "stable", dict(seconds=59)),
            ("tree", "fault", dict(tree=False)),
            ("tree", "process-exit", dict(code=0)),
            ("tree", "recovered-before-cleanup", dict(journal=True)),
            ("quit", "idempotence-1", dict(hosts=[1])),
            ("quit", "idempotence-2", dict(processes=[3])),
            ("quit", "passed", dict(seconds=float("nan"))),
        ):
            rows = events(name)
            event(rows, phase).update(changes)
            with self.subTest(name=name, phase=phase), self.assertRaises(ValueError):
                check_case(name, rows, "a" * 64)

    def test_audit_reads_only_the_expected_jsonl_and_never_runs_the_binary(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            exe = root / "smoothdeck.exe"
            exe.write_bytes(b"fixture, not executable")
            digest = fingerprint(exe)
            for name in CASES:
                (root / name).mkdir()
                log = root / name / "observations.jsonl"
                log.write_text("".join(json.dumps(row) + "\n" for row in events(name, digest)),
                               encoding="utf8")
            report = audit(exe, root)
            self.assertTrue(report["ok"], report)
            self.assertEqual(report["sha256"], digest)
            self.assertEqual(len(report["cases"]), 6)
            text = log.read_text(encoding="utf8")
            log.write_text(text.replace("synthetic", "other-run"), encoding="utf8")
            self.assertFalse(audit(exe, root)["ok"])
            (root / "restore" / "observations.jsonl").unlink()
            log.write_bytes(b"secret-private-path")
            report = audit(exe, root)
            self.assertFalse(report["ok"])
            self.assertFalse(report["cases"]["restore"]["ok"])
            self.assertFalse(report["cases"]["tree"]["ok"])
            self.assertNotIn("secret-private-path", json.dumps(report))
            self.assertEqual(log.read_bytes(), b"secret-private-path")
            exe.write_bytes(b"different")
            self.assertFalse(any(case["ok"] for case in audit(exe, root)["cases"].values()))

    def test_collector_and_reader_agree_on_an_entire_mock_trial(self):
        baseline = fixture()
        running = dict(shell=baseline, hosts=[17], processes=[17], journal=False)
        clean = dict(shell=baseline, hosts=[], processes=[], journal=False)
        with TemporaryDirectory() as folder, patch("recovery.snapshot", return_value=baseline):
            root = Path(folder)
            exe = root / "smoothdeck.exe"
            exe.write_bytes(b"mocked")
            case = Case(root, "trial", exe)
            with (
                patch("recovery.hosts", return_value={}),
                patch("recovery.processes", return_value=[]),
                patch("recovery.sys.getwindowsversion", create=True, return_value=Mock(build=22631)),
                patch("recovery.subprocess.Popen") as start,
                patch("recovery.time.sleep"),
                patch.object(case, "ready", return_value=running),
                patch.object(case, "observe", return_value=clean),
                patch.object(case, "cli"),
                redirect_stdout(io.StringIO()),
            ):
                start.return_value.wait.return_value = 0
                case.run()
            text = (case.home / "observations.jsonl").read_text(encoding="utf8")
            rows = [json.loads(line) for line in text.splitlines()]
            self.assertEqual(check_case("trial", rows, fingerprint(exe)), 22631)
