"""Pure acceptance checks. These never launch the app or change Explorer."""
from copy import deepcopy
import ctypes as c
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

from recovery import Case, clean_exit, expected_journal, takeover_active
from shell_probe import AppBarData, MonitorInfo, ProcessEntry, processes


def fixture():
    return dict(appbar=0, icons=False,
                taskbars={"main": dict(kind="Shell_TrayWnd", visible=True),
                          "left": dict(kind="Shell_SecondaryTrayWnd", visible=False)},
                monitors={"main": dict(bounds=[0, 0, 1920, 1080], work=[0, 0, 1920, 1032],
                                       primary=True, dpi=[96, 96]),
                          "left": dict(bounds=[-2560, -200, 0, 1240], work=[-2560, -200, 0, 1168],
                                       primary=False, dpi=[144, 144])})


class ShellAssertions(unittest.TestCase):
    def test_snapshot_captures_zero_flags_and_previously_hidden_windows(self):
        baseline = fixture()
        expected = expected_journal(baseline)
        self.assertEqual(expected["taskbar_state"], 0)
        self.assertFalse(expected["desktop_icons_were_visible"])
        self.assertEqual(expected["taskbar_visibility"], {"main": True, "left": False})
        self.assertFalse(takeover_active(baseline))
        active = deepcopy(baseline)
        active["taskbars"]["main"]["visible"] = False
        active["appbar"] = 1
        self.assertTrue(takeover_active(active))
        active["monitors"]["main"]["work"][3] = 1080
        self.assertFalse(takeover_active(active))

    def test_any_work_area_edge_or_shell_change_fails_recovery(self):
        baseline = fixture()
        clean = dict(shell=deepcopy(baseline), processes=[], hosts=[], journal=False)
        self.assertTrue(clean_exit(baseline, clean))
        for monitor in ("left", "main"):
            for edge in range(4):
                changed = deepcopy(clean)
                changed["shell"]["monitors"][monitor]["work"][edge] += 1
                self.assertFalse(clean_exit(baseline, changed))
            changed = deepcopy(clean)
            bar = changed["shell"]["taskbars"][monitor]
            bar["visible"] = not bar["visible"]
            self.assertFalse(clean_exit(baseline, changed))
        for key, value in (("icons", True), ("appbar", 1)):
            changed = deepcopy(clean)
            changed["shell"][key] = value
            self.assertFalse(clean_exit(baseline, changed))
        for key, value in (("processes", [2]), ("hosts", [5]), ("journal", True)):
            self.assertFalse(clean_exit(baseline, dict(clean, **{key: value})))

    def test_failed_recovery_never_calls_manual_restore_before_capturing_failure(self):
        case = Case.__new__(Case)
        case.name = "stable-crash"
        case.before = fixture()
        observed = dict(shell=case.before, processes=[12], hosts=[], journal=True)
        with (
            patch.object(case, "app", create=True) as app,
            patch.object(case, "cli") as cli,
            patch.object(case, "record"),
            patch.object(case, "observe", return_value=observed),
            patch("recovery.time.monotonic", side_effect=[0, 50]),
        ):
            app.wait.return_value = 101
            with self.assertRaisesRegex(RuntimeError, "Initial recovery failed"):
                case.check_exit()
            cli.assert_not_called()

    @unittest.skipUnless(sys.platform == "win32" and c.sizeof(c.c_void_p) == 8, "Windows x64 ABI")
    def test_win32_struct_sizes_and_process_iteration(self):
        self.assertEqual(c.sizeof(AppBarData), 48)
        self.assertEqual(c.sizeof(MonitorInfo), 104)
        self.assertEqual(c.sizeof(ProcessEntry), 568)
        self.assertIn(os.getpid(), processes(Path(sys.executable)))


if __name__ == "__main__":
    unittest.main()
