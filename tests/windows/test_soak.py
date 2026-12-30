"""Exercise the offline protocol with generated observations only. No desktop operations."""
from contextlib import ExitStack
import ctypes as c
import io
import os
import sys
import time
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from recovery import fingerprint
from workspace import current_runtime
from soak_evidence import COUNT, DAY_MS, assess, review_soak
from test_evidence import events


def protocol(digest="a" * 64):
    log = events("quit", digest)
    run = "abc1" * 8
    start = 1_780_000_000_000
    log[0]["run"] = run
    for row in log[3:]:
        row["seconds"] += DAY_MS / 1000
    identity = dict(run=run, host="3a" * 32, pid=3, created=start-3000, watcher=5, watcherCreated=start-2000)
    header = dict(kind="start", schema=1, platform="windows11", protocol="takeover-24h",
                  build=22631, architecture=64, sha256=digest, cpus=8, **identity)
    samples = []
    for i in range(COUNT):
        samples.append(dict(kind="sample", index=i, wall=start+60000*i, monotonic=45000+60000*i,
                            awake=44000+60000*i, cpu100ns=200000+300000*i, privateBytes=48 << 20,
                            workingSet=55 << 20, handles=379, user=30, gdi=57, responseUs=700,
                            toggleUs=[5000, 6000] if i % 5 == 0 else [], desktop=log[2], **identity))
    end = dict(kind="end", run=run, sha256=digest, count=len(samples), observations="b"*64)
    return [header, *samples, end], log


class SoakTests(unittest.TestCase):
    @unittest.skipUnless(os.name == "nt" and current_runtime() != "wine", "native Windows counters")
    def test_probe_reads_only_the_current_test_process_on_windows(self):
        from soak import Memory, ProcessProbe, machine_tag
        self.assertEqual(c.sizeof(Memory), 80)
        with ExitStack() as stack:
            gdi = c.WinDLL("gdi32")
            gdi.CreateSolidBrush.argtypes = (c.c_uint32,)
            gdi.CreateSolidBrush.restype = c.c_void_p
            gdi.DeleteObject.argtypes = (c.c_void_p,)
            brush = gdi.CreateSolidBrush(0x55aa55)
            self.assertTrue(brush)
            stack.callback(gdi.DeleteObject, brush)
            probe = ProcessProbe(stack, os.getpid(), Path(sys.executable))
            born, cpu = probe.times()
            self.assertLessEqual(born, time.time_ns() // 1_000_000)
            self.assertGreaterEqual(cpu, 0)
            counters = probe.counters()
            for name in ("handles", "privateBytes", "workingSet", "gdi"):
                self.assertGreater(counters[name], 0)
            stamps = probe.clocks()
            self.assertLessEqual(stamps["awake"], stamps["monotonic"] + 1000)
            self.assertNotEqual(machine_tag("a"), machine_tag("b"))

    def test_continuous_day_with_recovery_and_toggle_pairs(self):
        rows, log = protocol()
        summary = assess(rows, log, "a"*64, "b"*64)
        self.assertEqual(summary["samples"], 1441)
        self.assertEqual(summary["durationMs"], DAY_MS)
        self.assertEqual(summary["toggles"], 578)
        self.assertEqual(summary["resources"]["handles"]["growth"], 0)
        self.assertNotIn("pid", json.dumps(summary))
        for wrong in (rows[:-1], rows[:-2]+rows[-1:], rows[:27]+rows[28:], rows[:3]+rows):
            with self.assertRaises(ValueError):
                assess(wrong, log, "a"*64, "b"*64)
        log[-2]["journal"] = True
        with self.assertRaisesRegex(ValueError, "recovery"):
            assess(rows, log, "a"*64, "b"*64)

    def test_wrong_host_simulation_malformed_counters_missing_sample_and_suspension_fail(self):
        rows, log = protocol()
        cases = (
            (0, "platform", "wine"), (0, "protocol", "smoke"), (0, "build", 19045),
            (0, "sha256", "f"*64), (0, "architecture", 32), (1, "index", False),
            (9, "wall", 1), (8, "monotonic", 44000), (4, "host", "b"*64),
            (4, "pid", 10), (2, "created", 15), (3, "watcherCreated", 1),
            (7, "gdi", False), (8, "handles", 0), (5, "privateBytes", float("nan")),
            (7, "cpu100ns", 1), (2, "user", -1), (6, "toggleUs", []), (1, "toggleUs", [0, -1]),
            (2, "responseUs", 4000000), (4, "desktop", dict(log[2], processes=[3])),
            (-1, "observations", "3"*64), (-1, "count", 0), (4, "run", "3"*32),
        )
        for index, key, value in cases:
            modified = list(rows)
            modified[index] = dict(rows[index], **{key: value})
            with self.subTest(key=key), self.assertRaises(ValueError):
                assess(modified, log, "a"*64, "b"*64)
        for row in rows[40:-1]:
            row["awake"] -= 60000
        with self.assertRaises(ValueError):
            assess(rows, log, "a"*64, "b"*64)

    def test_warm_up_and_single_spikes_allowed_but_growth_rejected(self):
        for key, step in [("privateBytes", 1 << 18), ("workingSet", 1 << 18), ("handles", 1),
                          ("user", 1), ("gdi", 1)]:
            rows, log = protocol()
            for i, row in enumerate(rows[1:-1]):
                if i < 60 or i == 720:
                    row[key] += step * i
            assess(rows, log, "a"*64, "b"*64)
            for i, row in enumerate(rows[1:-1]):
                row[key] += i * step
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                assess(rows, log, "a"*64, "b"*64)

    def test_offline_reader_rejects_mixed_or_oversized_data_without_leaking_details(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            exe = root / "private.exe"
            exe.write_bytes(b"fake")
            observations = root / "quit" / "observations.jsonl"
            observations.parent.mkdir()
            samples = root / "samples.jsonl"
            self.assertFalse(review_soak(exe, root)["ok"])
            rows, log = protocol(fingerprint(exe))
            observations.write_bytes(lines(log))
            rows[-1]["observations"] = fingerprint(observations)
            samples.write_bytes(lines(rows))
            result = review_soak(exe, root)
            self.assertTrue(result["ok"], result)
            self.assertNotIn("private.exe", json.dumps(result))
            for data in (b'{"private":1,"private":2}\n', b'{"hidden":NaN}\n',
                         b'{"broken":', b"x"*35000, lines(rows[:-1])):
                samples.write_bytes(data)
                failed = review_soak(exe, root)
                self.assertFalse(failed["ok"])
                self.assertNotIn("private.exe", json.dumps(failed))
            samples.write_bytes(lines(rows))
            exe.write_bytes(b"changed")
            self.assertFalse(review_soak(exe, root)["ok"])

    def test_smoke_mode_and_wrong_runtime_are_not_accepted_as_production(self):
        import soak
        with patch.object(soak, "current_runtime", return_value="wine"), \
                patch.object(soak, "SoakCase") as case, patch("sys.stderr", io.StringIO()):
            with self.assertRaises(SystemExit):
                soak.main(["--disposable-vm", "--exercise-takeover", "test.exe", "new"])
            case.assert_not_called()


def lines(rows):
    return b"".join((json.dumps(row) + "\n").encode() for row in rows)
