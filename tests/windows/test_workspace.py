"""Workspace evidence checks use only isolated, in-memory examples."""
import unittest
from workspace import select_owned
from workspace_evidence import check, check_bounds, check_unplug, status


class WorkspaceChecks(unittest.TestCase):
    def test_only_unique_process_and_bounds_are_accepted(self):
        a, b = [10, 20, 210, 310], [30, 50, 240, 340]
        items = [dict(process="Py.EXE", id=i, state="normal", bounds=r) for i, r in enumerate([a, b])]
        self.assertEqual(select_owned(items, [a, b], "py.exe"), items)
        for wrong in [items[:1], items + [items[0]], [items[0], dict(items[1], state="protected")]]:
            with self.assertRaises(ValueError):
                select_owned(wrong, [a, b], "py.exe")

    def test_fail_closed_on_simulated_input_or_invalid_geometry(self):
        for data in (dict(runtime="wine", simulation=False), dict(runtime="windows11", simulation=True)):
            with self.assertRaisesRegex(ValueError, "Windows 11"):
                check(data, "a"*64)
        for bad in [[0, 0, True, 200], [0, 1, 0, 40], [], [2, 3, 4, 5.0], [0, 0, 5000000, 1000]]:
            with self.assertRaises(ValueError):
                check_bounds(bad)

    def test_rollback_failure_or_forged_boolean_is_rejected(self):
        data = dict(version=1, operation="restore", success=True, pending=0, rollback=[],
                    items=[{"outcome": "restored"}])
        status(data, "restore", ["restored"])
        for field, value in [("pending", False), ("success", 1), ("items", []),
                             ("rollback", [{}]), ("operation", "preview")]:
            with self.assertRaises(ValueError):
                status(dict(data, **{field: value}), "restore", ["restored"])

    def test_unplug_requires_distinct_external_display(self):
        with self.assertRaisesRegex(ValueError, "second"):
            check_unplug({"inventory": {"displays": [{"primary": True}]}}, "test")
