"""No real desktop, account or installation is needed for these preflight tests."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import acceptance as ac
import preflight as pf
from test_release_image import image
from test_recovery import fixture


class Preflight(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory(prefix="private-test-")
        self.addCleanup(area.cleanup)
        self.folder = Path(area.name)
        self.exe = self.folder / "smoothdeck.exe"
        self.exe.write_bytes(image())
        self.session = self.folder / "private-review"
        self.plan = ac.initialize(self.exe, self.session)
        self.base = dict(native=True, explorer=True, standardUser=True, idle=True, unlocked=True,
                         resources=True, executable=True, mixedDpi=False, oneScreen=True, twoScreens=False,
                         review=True, powershell=True, cleanProfile=True, certificatePair=False, publisher=False)

    def test_scenarios_require_the_right_screen_and_installer_conditions(self):
        needs = pf.requirements(self.base)
        self.assertEqual(set(needs), {"trial", *ac.FILES})
        self.assertTrue(all(not needs[k] for k in ("trial", "performance", "shortcut", "recovery", "soak")))
        self.assertIn("mixedDpi", needs["display"])
        self.assertIn("twoScreens", needs["workspace"])
        self.assertIn("certificatePair", needs["lifecycle"])
        two = pf.requirements(dict(self.base, oneScreen=False, mixedDpi=True, twoScreens=True,
                                   publisher=True, certificatePair=True))
        for name in ("lifecycle", "workspace", "display"):
            self.assertFalse(two[name])
        self.assertEqual(two["performance"], ["oneScreen"])
        self.assertEqual(two["trial"], ["oneScreen"])
        for key in ("native", "explorer", "standardUser", "idle", "unlocked", "resources", "review"):
            wrong = pf.requirements(dict(self.base, **{key: False}))
            self.assertTrue(all(key in v for v in wrong.values()), key)
        for key in ("powershell", "cleanProfile", "publisher", "certificatePair"):
            wrong = pf.requirements(dict(self.base, **{key: False}))
            self.assertIn(key, wrong["lifecycle"])

    def test_non_native_preflight_never_runs_a_command_or_reads_a_profile(self):
        before = sorted(self.folder.rglob("*"))
        with patch.object(pf, "current_runtime", return_value="wine"), \
             patch.object(pf, "desktop", side_effect=AssertionError("unexpected desktop access")), \
             patch("subprocess.run", side_effect=AssertionError("unexpected command")), \
             patch("subprocess.Popen", side_effect=AssertionError("unexpected command")):
            report = pf.inspect(self.exe, "trial")
        self.assertFalse(report["ok"])
        self.assertFalse(report["evidence"])
        self.assertIn("native", report["missing"]["trial"])
        self.assertNotIn("private-", json.dumps(report))
        self.assertEqual(before, sorted(self.folder.rglob("*")))

    def test_session_id_and_executable_are_checked_without_exposing_them(self):
        with patch.object(pf, "current_runtime", return_value="windows11"), \
             patch.object(pf, "desktop", return_value=pf.summarize(fixture(), False, True, True, True, 22631)), \
             patch.object(pf, "resources", return_value=True), \
             patch.dict(os.environ, {"SMOOTHDECK_REVIEW_ID": self.plan["reviewId"]}):
            result = pf.inspect(self.exe, "recovery", self.session)
            self.assertTrue(result["ok"], result)
            self.assertFalse(result["evidence"])
            self.assertNotIn("private-", json.dumps(result))
            self.assertNotIn(self.plan["reviewId"], json.dumps(result))
            os.environ["SMOOTHDECK_REVIEW_ID"] = "b"*32
            self.assertIn("review", pf.inspect(self.exe, "soak", self.session)["missing"]["soak"])
            os.environ["SMOOTHDECK_REVIEW_ID"] = self.plan["reviewId"]
            self.exe.write_bytes(image(True))
            self.assertFalse(pf.inspect(self.exe, "recovery", self.session)["ok"])

    def test_shell_summary_omits_device_names_and_no_shell_fails_closed(self):
        shell = fixture()
        shell["monitors"]["PRIVATE-screen"] = dict(next(iter(shell["monitors"].values())),
                                                  primary=False, dpi=[192, 192])
        state = pf.summarize(shell, True, False, False, True, 22631)
        self.assertTrue(state["mixedDpi"])
        self.assertFalse(state["unlocked"])
        self.assertNotIn("PRIVATE-screen", json.dumps(state))
        with patch.object(pf, "current_runtime", return_value="windows11"), \
             patch.object(pf, "desktop", side_effect=OSError("private-user-data")), \
             patch.object(pf, "resources", return_value=True):
            report = pf.inspect(self.exe, "performance")
            self.assertFalse(report["ok"])
            self.assertIn("explorer", report["missing"]["performance"])
            self.assertNotIn("private", json.dumps(report))
