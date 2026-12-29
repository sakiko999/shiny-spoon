"""Synthetic examples of the PowerShell sampling format. No benchmark is run."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from check_benchmark import audit, MAX_BYTES


def samples(binary, shift=0):
    report = dict(
        schema=1, capturedUtc="2026-01-01T12:34:56.1234567Z",
        binarySha256=hashlib.sha256(binary).hexdigest().upper(),
        windowsBuild="10.0.22631.1234", cpu=["PRIVATE-model"], logicalProcessors=4,
        graphics=[dict(Name="PRIVATE-driver", DriverVersion="1.2.3.4",
                       CurrentHorizontalResolution=1920, CurrentVerticalResolution=1080,
                       CurrentRefreshRate=60)],
        dpi=144, rounds=5, idleSeconds=60, pairs=20, runs=[],
    )
    for i in range(5):
        start = 40 * i + shift
        report["runs"].append(dict(
            round=i + 1, coldProfileMs=500 + i + shift, idleCpuPct=i / 10,
            workingSetMaxMiB=90 + i, handlesMax=200 + i, idleHandleDelta=i - 3,
            toggleMs=list(range(start + 40, start, -1)), toggleP95Ms=start + 38,
        ))
    return report


class PerformanceEvidence(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="PRIVATE-perf-")
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.exe, self.report = root / "candidate.exe", root / "samples.json"
        self.exe.write_bytes(b"not an executable")
        self.old = (root / "old.exe", root / "old.json")
        self.old[0].write_bytes(b"baseline")
        self.old[1].write_text(json.dumps(samples(b"baseline")), encoding="utf-8")

    def review(self, data, compare=False):
        raw = json.dumps(data).encode("utf-8-sig")
        self.report.write_bytes(raw)
        result = audit(self.exe, self.report, self.old if compare else None)
        self.assertEqual(self.report.read_bytes(), raw)
        self.assertNotIn("PRIVATE", json.dumps(result))
        return result

    def test_nearest_rank_is_pooled_and_comparison_is_candidate_minus_baseline(self):
        result = self.review(samples(self.exe.read_bytes(), 7), compare=True)
        self.assertTrue(result["ok"])
        summary = result["candidate"]["summary"]
        self.assertEqual(summary, dict(rounds=5, toggleSamples=200, coldProfileMedianMs=509,
                                      idleCpuMedianPct=0.2, handlesMax=204, workingSetMaxMiB=94,
                                      toggleP95Ms=197))
        self.assertEqual(result["candidate"]["idleHandleDeltas"], [-3, -2, -1, 0, 1])
        self.assertTrue(result["candidate"]["defaultProtocol"])
        self.assertEqual(result["baseline"]["summary"]["toggleP95Ms"], 190)
        self.assertEqual(result["delta"]["toggleP95Ms"], 7)
        self.assertEqual(result["delta"]["idleCpuMedianPct"], 0)
        self.assertNotIn("toggleSamples", result["delta"])

    def test_warmup_is_identified_and_cannot_be_compared_to_a_full_run(self):
        report = samples(self.exe.read_bytes())
        report.update(rounds=1, idleSeconds=5, runs=report["runs"][:1])
        self.assertFalse(self.review(report)["candidate"]["defaultProtocol"])
        self.assertFalse(self.review(report, compare=True)["ok"])

    def test_missing_rounds_mismatched_digests_and_nonphysical_values_fail(self):
        changes = [
            lambda d: d.update(binarySha256="0" * 64),
            lambda d: d.update(capturedUtc="bad"),
            lambda d: d.update(schema=True),
            lambda d: d.update(logicalProcessors=0),
            lambda d: d.update(windowsBuild="10.0.19045.1000"),
            lambda d: d.update(pairs="20"),
            lambda d: d.update(graphics=[]),
            lambda d: d["runs"].pop(),
            lambda d: d["runs"][2].update(round=1),
            lambda d: d["runs"][2].update(workingSetMaxMiB=-1),
            lambda d: d["runs"][2].update(handlesMax=0.5),
            lambda d: d["runs"][2].update(idleHandleDelta=-500),
            lambda d: d["runs"][2].update(idleCpuPct=float("nan")),
            lambda d: d["runs"][2].update(coldProfileMs=float("inf")),
            lambda d: d["runs"][2].update(toggleP95Ms=200),
            lambda d: d["runs"][2]["toggleMs"].pop(),
            lambda d: d["runs"][2]["toggleMs"].append(5),
            lambda d: d["runs"][2]["toggleMs"].__setitem__(0, -1),
            lambda d: d["runs"][2]["toggleMs"].__setitem__(0, False),
        ]
        for index, change in enumerate(changes):
            with self.subTest(index=index):
                report = samples(self.exe.read_bytes())
                change(report)
                self.assertFalse(self.review(report)["ok"])

    def test_different_hardware_and_wrong_baseline_exe_never_emit_a_delta(self):
        for field, value in (("dpi", 192), ("cpu", ["PRIVATE-different"]),
                             ("windowsBuild", "10.0.26100.0"), ("logicalProcessors", 8),
                             ("idleSeconds", 1), ("CurrentRefreshRate", 75)):
            report = samples(self.exe.read_bytes())
            if field in report:
                report[field] = value
            else:
                report["graphics"][0][field] = value
            result = self.review(report, compare=True)
            self.assertFalse(result["ok"])
            self.assertNotIn("delta", result)
        self.old[0].write_bytes(b"some other build")
        self.assertFalse(self.review(samples(self.exe.read_bytes()), compare=True)["ok"])

    def test_truncated_oversized_or_duplicate_fields_return_a_safe_failure(self):
        for raw in [b"{PRIVATE", b"\xff", b" " * (MAX_BYTES + 1), b"[]",
                    b'{"schema":1,"schema":1}', b"[" * 2000 + b"]" * 2000]:
            self.report.write_bytes(raw)
            result = audit(self.exe, self.report)
            self.assertFalse(result["ok"])
            self.assertNotIn("PRIVATE", json.dumps(result))
        self.report.unlink()
        self.assertFalse(audit(self.exe, self.report)["ok"])
