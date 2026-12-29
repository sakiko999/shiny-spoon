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


def extended(name):
    rows = events("trial" if name == "display" else "quit")
    base = rows[0]["shell"]
    rows[0]["case"] = name
    extra = []
    if name == "session":
        for i, phase in enumerate(("before-restart", "after-restart", "after-unlock")):
            if i == 2:
                extra.append(dict(phase="locked"))
            extra.append(dict(deepcopy(rows[1]), phase=phase, explorer_pid=21 if i else 19,
                              tray=[0, 0, 10, 10]))
    elif name == "display":
        disconnected = deepcopy(base)
        del disconnected["monitors"]["main"]
        disconnected["monitors"]["left"]["primary"] = True
        disconnected["taskbars"] = {"left": base["taskbars"]["main"]}
        for phase, shell in (("initial", base), ("disconnected", disconnected), ("reconnected", base)):
            screen = next(m for m in shell["monitors"].values() if m["primary"])
            windows = {name: dict(bounds=screen[area], dpi=screen["dpi"][0]) for name, area in (
                ("Desktop", "bounds"), ("TaskbarShow", "work"), ("TaskbarInput", "work"))}
            extra.append(dict(phase=phase, shell=shell, windows=windows))
    elif name == "shortcut":
        extra = [dict(phase="shortcut-claimed"), dict(phase="shortcut-released")]
    elif name == "conflict":
        rows.insert(1, dict(phase="warning-before-takeover", shell=base, journal=False))
        rows.append(dict(phase="owner-released"))
    rows[3:3] = extra
    return [dict(row, seconds=i) for i, row in enumerate(rows)]


class ExtendedTests(unittest.TestCase):
    def test_each_suite_demands_its_own_steps(self):
        for name in ("session", "shortcut", "conflict", "display"):
            rows = extended(name)
            with self.subTest(name=name):
                self.assertEqual(check_case(name, rows, "a" * 64), 22631)
                for i in range(len(rows)):
                    with self.assertRaises(ValueError):
                        check_case(name, rows[:i]+rows[i+1:], "a" * 64)

    def test_measurements_are_rechecked_instead_of_trusting_phase_names(self):
        for name, phase, changes in (
            ("session", "after-restart", dict(explorer_pid=19)),
            ("session", "after-unlock", dict(tray=[0, 0, 0, 10])),
            ("session", "after-unlock", dict(saved={})),
            ("session", "after-unlock", dict(journal=False)),
            ("display", "active", dict(journal=True)),
            ("display", "disconnected", dict(shell=fixture())),
            ("display", "reconnected", dict(windows=event(extended("display"), "disconnected")["windows"])),
            ("conflict", "warning-before-takeover", dict(journal=True)),
        ):
            rows = extended(name)
            event(rows, phase).update(changes)
            with self.subTest(name=name, phase=phase), self.assertRaises(ValueError):
                check_case(name, rows, "a" * 64)

    def test_display_launcher_cannot_take_over_the_shell(self):
        from display import DisplayCase
        with TemporaryDirectory() as folder, patch("recovery.snapshot", return_value=fixture()):
            root = Path(folder)
            exe = root / "smoothdeck.exe"
            exe.write_bytes(b"mocked")
            case = DisplayCase(root, "display", exe)
            with (
                patch("recovery.hosts", return_value={}),
                patch("recovery.processes", return_value=[]),
                patch("recovery.sys.getwindowsversion", create=True, return_value=Mock(build=22631)),
                patch("recovery.subprocess.Popen") as start,
                patch.object(case, "ready", side_effect=RuntimeError("stop")),
            ):
                with self.assertRaisesRegex(RuntimeError, "stop"):
                    case.start()
                self.assertEqual(start.call_args.args[0], [exe, "--try"])


class InvalidEvidenceTests(unittest.TestCase):
    def test_plausible_phase_sequences_still_need_consistent_measurements(self):
        cases = [
            ("active", lambda r: r["saved"].update(taskbar_hidden=1)),
            ("active", lambda r: r["shell"].update(appbar=7)),
            ("active", lambda r: r["shell"]["monitors"]["main"].update(work=[0, -5, 1920, 1032])),
            ("active", lambda r: r["shell"]["monitors"]["left"].update(primary=0)),
            ("active", lambda r: r["shell"]["monitors"]["left"].update(dpi=[192, 192])),
            ("isolated", lambda r: r.update(hosts=[3.0])),
            ("isolated", lambda r: r.update(processes=[3, 7])),
            ("isolated", lambda r: r["shell"]["taskbars"].pop("left")),
            ("idempotence-2", lambda r: r["shell"].update(icons=0)),
            ("recovered-before-cleanup", lambda r: r["shell"]["taskbars"]["main"].update(visible=1)),
        ]
        for index, (phase, mutate) in enumerate(cases):
            with self.subTest(index=index):
                rows = events("quit")
                # JSON records are independent even if two samples initially matched.
                rows = json.loads(json.dumps(rows))
                mutate(event(rows, phase))
                with self.assertRaises(ValueError):
                    check_case("quit", rows, "a" * 64)

    def test_duplicate_fields_and_nonfinite_tokens_never_enter_review(self):
        from evidence import review
        with TemporaryDirectory() as directory:
            path = Path(directory) / "observations.jsonl"
            valid = "".join(json.dumps(row) + "\n" for row in events("quit"))
            for bad in ['"version": 3,', '"PRIVATE": NaN,', '"PRIVATE": Infinity,']:
                path.write_text(valid.replace("{", "{" + bad, 1), encoding="utf8")
                report = review(path, "quit", "a" * 64)
                self.assertFalse(report["ok"])
                self.assertNotIn("PRIVATE", json.dumps(report))
