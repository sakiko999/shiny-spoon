import json
import unittest
from unittest.mock import patch

from queue_tasks import QUEUE, install, pick, validate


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
