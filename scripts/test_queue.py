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
