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


def synthetic_workspace():
    """Non-runnable geometry examples to exercise offline report handling."""
    local = dict(id="display-"+"1"*16, primary=True, work=[0, 0, 1600, 860])
    external = dict(id="display-"+"2"*16, primary=False, work=[1600, 0, 3200, 860])
    ids = ["window-" + str(i)*16 for i in (1, 2)]
    process = "test-fixture.exe"
    original = [[20, 40, 270, 320], [460, 30, 700, 260]]
    expected = [[0, 0, 800, 860], [800, 0, 1600, 860]]
    manual = [100, 100, 350, 380]
    second = [2400, 0, 3200, 860]
    inventory = dict(version=1, displays=[local, external], windows=[
        dict(id=wid, process=process, state="normal", bounds=rect) for wid, rect in zip(ids, original)])
    plan = dict(version=1, placements=[dict(window=ids[i], process=process, display="primary",
                frame=[i*5000, 0, (i+1)*5000, 10000]) for i in range(2)])

    def entry(index, outcome, **fields):
        return dict(id=ids[index], process=process, outcome=outcome, **fields)

    def result(operation, *items, pending=0, rollback=None):
        return dict(version=1, operation=operation, success=rollback is None, pending=pending,
                    rollback=rollback or [], items=list(items))

    def preview(i, dest, display=local, fallback=False):
        return entry(i, "planned", target=dest, before=original[i], display=display["id"], fallback=fallback)

    def moved(slot):
        return dict(slot, outcome="moved", observed=slot["target"])

    reset = [entry(i, "restored", observed=original[i]) for i in (1, 0)]
    both = [preview(i, expected[i]) for i in range(2)]
    attempt = [reset[0], entry(0, "restored", observed=manual)]
    available, fallback = preview(1, second, external), preview(1, expected[1], fallback=True)
    unplug = dict(available=result("preview", available), placed=result("apply", moved(available), pending=1),
                  on_secondary=second, displays=[local], rescued=result("restore", entry(1, "changed")),
                  accessible=[manual, original[1]], fallback=result("preview", fallback),
                  applied=result("apply", moved(fallback), pending=1), observed=expected[1],
                  restored=result("restore", reset[0]))
    return dict(inventory=inventory, workspace=plan, preview=result("preview", *both),
                offline=result("preview", *both), applied=result("apply", *map(moved, both), pending=2),
                observed=expected, restored=result("restore", *reset), after_restore=original,
                stale=result("preview", dict(id=None, outcome="missing", target=None)),
                manual=[manual, expected[1]], manual_undo=result(
                    "restore", reset[0], entry(0, "changed", target=None)),
                after_manual=[manual, original[1]], partial=result(
                    "apply", moved(both[0]), entry(1, "failed", target=expected[1], observed=original[1]),
                    rollback=attempt), after_partial=[manual, original[1]], unplug=unplug)
