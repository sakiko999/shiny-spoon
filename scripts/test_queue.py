import json
import unittest
from unittest.mock import patch

from queue_tasks import QUEUE, install, pick, queue_report, validate


class QueueTests(unittest.TestCase):
    def setUp(self):
        self.tasks = json.loads(QUEUE.read_text(encoding="utf8"))
        validate(self.tasks)
        self.a, self.b = [dict(self.tasks[0], id=f"TEST-00{i}", status="ready",
                               priority=i, depends=[], risk="L1",
                               scope=[f"crates/deck-core/tests/t{i}.rs"]) for i in (1, 2)]

    def test_invalid_graph(self):
        for dep in ("TEST-001", "TEST-002", "BAD-001"):
            with self.assertRaises(ValueError):
                validate([dict(self.a, depends=[dep]), self.b])
        with self.assertRaises(ValueError):
            validate([self.a, self.a])

    def test_dependencies_and_stage(self):
        self.a["status"] = "blocked"
        self.b["depends"] = [self.a["id"]]
        self.assertIsNone(pick([self.a, self.b]))
        self.b.update(depends=[], milestone="0.4")
        self.assertIsNone(pick([self.a, self.b]))
        self.a["status"] = "done"
        self.assertEqual(pick([self.a, self.b]), self.b)

    def test_risk_boundary(self):
        for change in (dict(risk="L3"), dict(scope=[".github/workflows/build.yml"]),
                       dict(scope=["crates/deck-core/tests/../src/lib.rs"])):
            a = dict(self.a, **change)
            self.assertEqual(pick([a, self.b]), a)
            self.assertEqual(pick([a, self.b], True), self.b)
            with self.assertRaises(ValueError):
                install(a, b"#[test]")

    def test_no_overwrite(self):
        with patch("pathlib.Path.open", side_effect=FileExistsError) as op:
            with self.assertRaises(FileExistsError):
                install(self.a, b"#[test] fn check() {}")
            op.assert_called_once_with("xb")

    def test_install_in_scratch_checkout(self):
        import subprocess
        import sys
        import tempfile
        from pathlib import Path

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / QUEUE).parent.mkdir()
            (root / QUEUE).write_text(json.dumps([self.a, self.b]), encoding="utf8")
            test = root / self.a["scope"][0]
            test.parent.mkdir(parents=True)
            data = b"#[test] fn example() { assert_eq!(2+2, 4); }"
            (root / "proposal.rs").write_bytes(data)
            cli = [sys.executable, str(Path("scripts/queue_tasks.py").resolve())]
            subprocess.run(cli + ["install", self.a["id"], "proposal.rs"], cwd=root, check=True)
            self.assertEqual(test.read_bytes(), data)
            following = subprocess.check_output(cli + ["auto"], cwd=root)
            self.assertEqual(json.loads(following)["id"], self.b["id"])

    def test_report_distinguishes_review_dependency_and_blocked_tasks(self):
        review = dict(self.a, status="review", evidence="requires Windows")
        waiting = dict(self.b, depends=[review["id"]])
        blocked = dict(self.a, id="TEST-003", status="blocked", evidence="lab offline")
        later = dict(self.b, id="TEST-004", milestone="0.4")
        report = queue_report([review, waiting, blocked, later])
        self.assertEqual(report["stage"], "M0")
        self.assertEqual(report["counts"], {"done": 0, "ready": 1, "review": 1, "blocked": 1})
        self.assertIsNone(report["next"])
        self.assertIsNone(report["auto"])
        self.assertEqual(report["reviewable"], [review["id"]])
        self.assertEqual(report["waiting"], {waiting["id"]: [review["id"]]})
        self.assertEqual(report["blocked"], {blocked["id"]: "lab offline"})
        self.assertEqual(report["eligible"], [])
        review["status"] = "done"
        opened = queue_report([review, waiting, blocked, later])
        self.assertEqual(opened["auto"], waiting["id"])
        self.assertEqual(opened["eligible"], [waiting["id"]])

    def test_report_matches_picker_and_handles_completed_roadmap(self):
        for tasks in (self.tasks, [dict(self.a, risk="L3"), self.b], [dict(self.a, status="done")]):
            data = queue_report(tasks)
            for name, auto in (("next", False), ("auto", True)):
                selected = pick(tasks, auto)
                self.assertEqual(data[name], selected and selected["id"])
        self.assertIsNone(queue_report([dict(self.a, status="done")])["stage"])

    def test_report_is_read_only_and_never_offers_dependent_review(self):
        import subprocess
        import sys

        x = dict(self.a, status="review", evidence="ok")
        y = dict(self.b, status="review", evidence="also prepared", depends=[x["id"]])
        self.assertEqual(queue_report([x, y])["reviewable"], [x["id"]])
        before = QUEUE.read_bytes()
        output = subprocess.check_output([sys.executable, "scripts/queue_tasks.py", "report", "--json"])
        self.assertEqual(json.loads(output), queue_report(self.tasks))
        self.assertEqual(QUEUE.read_bytes(), before)

    def test_schema_rejects_mutable_or_ambiguous_assignments(self):
        for change in (dict(priority=True), dict(priority=1.0), dict(scope="file"),
                       dict(scope=["a", "a"]), dict(scope=["src/./module"]),
                       dict(depends=[1]), dict(evidence=123), dict(status="review", evidence="   ")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate([dict(self.a, **change)])
        with self.assertRaises(ValueError):
            validate([self.a, dict(self.b, scope=self.a["scope"])])
        with self.assertRaises(ValueError):
            validate([self.a, dict(self.b, depends=[self.a["id"], self.a["id"]])])

    def test_failed_queue_replace_cleans_up_only_this_install(self):
        import tempfile
        from contextlib import chdir
        from pathlib import Path
        from queue_tasks import main

        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            QUEUE.parent.mkdir()
            target = Path(self.a["scope"][0])
            target.parent.mkdir(parents=True)
            original = json.dumps([self.a, self.b]).encode()
            QUEUE.write_bytes(original)
            proposal = Path("proposal.rs")
            proposal.write_bytes(b"#[test] fn example() {}")
            with patch("os.replace", side_effect=OSError("test failure")), self.assertRaises(OSError):
                main(["install", self.a["id"], str(proposal)])
            self.assertEqual(QUEUE.read_bytes(), original)
            self.assertEqual(list(QUEUE.parent.iterdir()), [QUEUE])
            self.assertFalse(target.exists())
            target.write_bytes(b"user file")
            with self.assertRaises(FileExistsError):
                main(["install", self.a["id"], str(proposal)])
            self.assertEqual(target.read_bytes(), b"user file")
            self.assertEqual(QUEUE.read_bytes(), original)

    def test_refuse_invalid_proposal_and_redirected_directories(self):
        import tempfile
        from contextlib import chdir
        from pathlib import Path

        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            target = Path(self.a["scope"][0])
            target.parent.mkdir(parents=True)
            for data in (b"#[test]\xff", b"#[test]\x00", b"#[test]" + b" " * 24000):
                with self.assertRaises(ValueError):
                    install(self.a, data)
                self.assertFalse(target.exists())
            outside = Path("other")
            outside.mkdir()
            target.parent.rmdir()
            try:
                target.parent.symlink_to(outside.resolve(), target_is_directory=True)
            except OSError:
                self.skipTest("directory symlinks unavailable on this runner")
            with self.assertRaises(ValueError):
                install(self.a, b"#[test] fn injected() {}")
            self.assertFalse(list(outside.iterdir()))

    def test_intervening_changes_are_preserved(self):
        import tempfile
        from contextlib import chdir
        from pathlib import Path
        from queue_tasks import apply_proposal, main

        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            QUEUE.parent.mkdir()
            target = Path(self.a["scope"][0])
            target.parent.mkdir(parents=True)
            proposal = Path("proposal.rs")
            proposal.write_bytes(b"#[test] fn changes() {}")
            tasks = [self.a.copy(), self.b]
            original = json.dumps(tasks).encode()
            updated = json.dumps([dict(self.a, risk="L2"), self.b]).encode()
            QUEUE.write_bytes(updated)
            with self.assertRaisesRegex(ValueError, "queue changed"):
                apply_proposal(tasks, tasks[0], proposal, original)
            self.assertEqual(QUEUE.read_bytes(), updated)
            self.assertFalse(target.exists())

            def edit_before_failure(*_):
                target.write_bytes(b"user changes")
                raise OSError("test failure")

            QUEUE.write_bytes(original)
            with patch("os.replace", side_effect=edit_before_failure), self.assertRaises(OSError):
                main(["install", self.a["id"], str(proposal)])
            self.assertEqual(target.read_bytes(), b"user changes")
            self.assertEqual(QUEUE.read_bytes(), original)
