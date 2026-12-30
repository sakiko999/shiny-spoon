"""Exercise the signed upgrade reviewer with in-memory fixtures, never an installed program."""
from copy import deepcopy
from hashlib import sha256
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from lifecycle_evidence import (LEGACY, MARKER, PHASES, assess, review_lifecycle, version_key)
from test_evidence import events
from test_soak import lines

NEW = "a" * 64
OLD = "b" * 64
PIN = "c" * 64
RUN = "12" * 16


def fixtures(digest=NEW, publisher=PIN, version="1.0.0", previous="1.0.0-rc.1"):
    before = dict(version=previous, sha256=OLD, publisher=publisher)
    after = dict(version=version, sha256=digest, publisher=publisher)
    prior = dict(version=1, page="migration-probe", sha256=sha256(LEGACY).hexdigest(),
                 marker=sha256(MARKER).hexdigest())
    latest = dict(prior, version=2, sha256="3" * 64)
    trial = events("trial", digest)
    trial[0]["run"] = RUN
    data = []
    for i, phase in enumerate(PHASES):
        file = None
        record = None
        backup = None
        state = None
        saved = None
        if phase in ("check-old", "check-new"):
            record = dict(schema=1, action="Check", current=before if phase == "check-old" else after)
        if phase in ("install", "backup", "upgrade", "rollback", "reinstall", "uninstall"):
            action = "Upgrade" if phase == "reinstall" else phase.capitalize()
            current = before if phase in ("install", "backup", "rollback") else after
            if phase == "uninstall":
                current = None
            previous = before if action == "Upgrade" else None
            backup = dict(id=f"{i:032x}", present=phase != "install")
            if backup["present"]:
                saved = latest if phase == "rollback" else prior
                backup.update(entries=5 if phase == "rollback" else 2, bytes=720,
                              sha256="5"*64 if phase == "rollback" else "6"*64)
            record = dict(schema=1, action=action, current=current, backup=backup,
                          profileRestored=phase == "rollback", previous=previous)
        if phase in ("install", "seed", "backup", "bad-hash", "rollback"):
            file = OLD
        elif phase in ("upgrade", "migrate", "reinstall"):
            file = digest
        if i >= PHASES.index("seed"):
            state = latest if phase == "migrate" else prior
        row = dict(phase=phase, elapsedMs=i*8000, utcMs=1_780_000_000_000+i*8000,
                   run=RUN, host="df"*32, shell=trial[0]["shell"], startup=False,
                   installed=file, profile=state, saved=saved, result=record,
                   code=1 if phase == "bad-hash" else 0)
        if phase == "start":
            row.update(schema=1, platform="windows11", build=22631, sha256=digest, previous=OLD,
                       publisher=publisher, tool="d"*64)
        if phase == "migrate":
            row.update(observations=sha256(lines(trial)).hexdigest(), legacyBackup=prior["sha256"])
        data.append(row)
    return deepcopy(data), trial


class LifecycleTests(unittest.TestCase):
    def test_semantic_order_and_rejected_versions(self):
        self.assertLess(version_key("1.0.0-rc.10"), version_key("1.0.0"))
        self.assertLess(version_key("1.0.0-rc.2"), version_key("1.0.0-rc.10"))
        for bad in ("1.0", "01.0.0", "1.0.0-rc.0", "1.0.0-preview", "1.0.0+extra", "65536.0.1"):
            with self.assertRaises(ValueError):
                version_key(bad)

    def test_full_upgrade_requires_every_step_and_original_profile(self):
        rows, trial = fixtures()
        obs = sha256(lines(trial)).hexdigest()
        self.assertEqual(assess(rows, trial, NEW, PIN, "1.0.0", "d"*64, obs)["build"], 22631)
        for i in range(len(rows)):
            with self.subTest(missing=rows[i]["phase"]), self.assertRaises(ValueError):
                assess(rows[:i] + rows[i+1:], trial, NEW, PIN, "1.0.0", "d"*64, obs)
        trial[-2]["journal"] = True
        with self.assertRaises(ValueError):
            assess(rows, trial, NEW, PIN, "1.0.0", "d"*64, obs)

    def test_clock_cannot_move_backwards_even_within_tolerance(self):
        steps, trial = fixtures()
        steps[-1].update(utcMs=steps[-2]["utcMs"]-10, elapsedMs=steps[-2]["elapsedMs"]+100)
        with self.assertRaisesRegex(ValueError, "timing"):
            assess(steps, trial, NEW, PIN, "1.0.0", "d"*64, sha256(lines(trial)).hexdigest())

    def test_wrong_signer_mismatched_snapshot_and_partial_uninstall_are_rejected(self):
        rows, trial = fixtures()
        for phase, path, value in [
            ("start", "tool", "4"*64), ("start", "platform", "wine"),
            ("check-new", "result.current.publisher", "5"*64),
            ("check-old", "result.current.version", "1.0.0"), ("upgrade", "code", 2),
            ("seed", "profile.marker", "0"*64), ("backup", "saved.version", 2),
            ("bad-hash", "code", 0), ("migrate", "legacyBackup", OLD), ("migrate", "profile.version", 1),
            ("rollback", "result.profileRestored", 1), ("rollback", "saved.version", 1),
            ("rollback", "result.backup.id", "../"), ("reinstall", "installed", OLD),
            ("uninstall", "profile", None), ("uninstall", "installed", NEW),
            ("end", "startup", True), ("end", "utcMs", 0), ("end", "host", "7"*64),
        ]:
            bad = deepcopy(rows)
            row = bad[PHASES.index(phase)]
            parts = path.split(".")
            for part in parts[:-1]:
                row = row[part]
            row[parts[-1]] = value
            with self.subTest(phase=phase, key=path), self.assertRaises(ValueError):
                assess(bad, trial, NEW, PIN, "1.0.0", "d"*64, sha256(lines(trial)).hexdigest())

    def test_offline_files_bound_to_manager_and_binary_and_missing_windows_fail(self):
        import lifecycle
        with TemporaryDirectory() as folder:
            root = Path(folder)
            exe = root / "probe.exe"
            exe.write_bytes(b"local fixture")
            tool = root / "manager.ps1"
            tool.write_bytes(b"placeholder")
            rows, trial = fixtures(sha256(exe.read_bytes()).hexdigest())
            rows[0]["tool"] = sha256(tool.read_bytes()).hexdigest()
            (root / "steps.jsonl").write_bytes(lines(rows))
            self.assertFalse(review_lifecycle(exe, root, PIN, "1.0.0", tool)["ok"])
            (root / "trial").mkdir()
            (root / "trial/observations.jsonl").write_bytes(lines(trial))
            result = review_lifecycle(exe, root, PIN, "1.0.0", tool)
            self.assertTrue(result["ok"], result)
            self.assertNotIn("probe.exe", json.dumps(result))
            tool.write_bytes(b"changed")
            self.assertFalse(review_lifecycle(exe, root, PIN, "1.0.0", tool)["ok"])
        with patch.object(lifecycle, "current_runtime", return_value="wine"), \
                patch("subprocess.run") as run, patch("sys.stderr", io.StringIO()):
            with self.assertRaises(SystemExit):
                lifecycle.main(["--disposable-vm", "--exercise-install", "new.exe", "old.exe", "test",
                                "--publisher-sha256", PIN, "--sha256", NEW, "--previous-sha256", OLD])
            run.assert_not_called()
