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

    def test_review_plan_simulates_only_prior_review_groups_and_preserves_priority(self):
        from queue_tasks import review_plan
        from copy import deepcopy
        tasks = []

        def add(key, status, dependencies=(), priority=1, milestone="M0"):
            tasks.append(dict(self.a, id=f"R-{key:03d}", risk="L2", status=status,
                              evidence="checked", depends=[f"R-{d:03d}" for d in dependencies],
                              priority=priority, milestone=milestone))

        add(1, "done")
        add(2, "review", [1], priority=2)
        add(3, "review")
        add(4, "review", [2, 3], priority=0)
        add(5, "review", [4])
        add(6, "ready")
        add(7, "review", [1, 6])
        add(8, "blocked")
        add(9, "review", [8, 3])
        add(10, "review", [7, 5])
        add(11, "review", [5], milestone="0.4")
        validate(tasks)
        original = deepcopy(tasks)
        plan = review_plan(tasks)
        self.assertEqual(plan["stage"], "M0")
        self.assertEqual([[item["id"] for item in group] for group in plan["groups"]],
                         [["R-003", "R-002"], ["R-004"], ["R-005"]])
        self.assertEqual(plan["waiting"], {"R-007": ["R-006"], "R-009": ["R-008"],
                                          "R-010": ["R-007"]})
        self.assertEqual(tasks, original)
        self.assertEqual(pick(tasks)["id"], "R-006")
        self.assertEqual(review_plan(tasks[:1]), {"stage": None, "groups": [], "waiting": {}})
        self.assertFalse(review_plan([tasks[5]])["groups"])

    def test_review_plan_cli_matches_actual_candidates_without_editing_the_checkout(self):
        from queue_tasks import review_plan
        import subprocess
        import sys

        original = QUEUE.read_bytes()
        output = subprocess.check_output([sys.executable, "scripts/queue_tasks.py", "review-plan", "--json"])
        plan = json.loads(output)
        self.assertEqual(plan, review_plan(self.tasks))
        current = queue_report(self.tasks)
        first = plan["groups"][0] if plan["groups"] else []
        self.assertEqual([t["id"] for t in first], current["reviewable"])
        seen = {t["id"] for t in self.tasks if t["status"] == "done"}
        for group in plan["groups"]:
            for t in group:
                self.assertLessEqual(set(t["depends"]), seen)
                self.assertEqual(t["status"], "review")
                self.assertEqual(t["milestone"], current["stage"])
                self.assertTrue(t["evidence"] and t["accept"] and t["risk"] and t["scope"])
            seen.update(t["id"] for t in group)
        self.assertEqual(QUEUE.read_bytes(), original)


class CheckoutIdentityTests(unittest.TestCase):
    def test_short_checkout_name_and_redirected_queue_are_distinct(self):
        from pathlib import Path
        from queue_tasks import local_path
        short = Path.cwd() / "RUNNER~1"
        long = Path.cwd().resolve()
        for actual, expected in ((long / QUEUE, True), (long / "outside.json", False)):
            with patch("pathlib.Path.cwd", return_value=short), patch(
                    "pathlib.Path.resolve", autospec=True,
                    side_effect=lambda p: long if p == short else actual):
                self.assertEqual(local_path(QUEUE), expected)
        self.assertFalse(local_path(Path("../.agent/tasks.json")))
        self.assertFalse(local_path(QUEUE.absolute()))
