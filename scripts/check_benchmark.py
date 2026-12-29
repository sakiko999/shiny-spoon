"""Review benchmark.ps1 raw samples offline. Neither executable is launched."""
import argparse
from datetime import datetime, timedelta
import hashlib
import json
import math
from pathlib import Path
import re


MAX_BYTES = 1024 * 1024
CONTROLS = ("windowsBuild", "cpu", "logicalProcessors", "graphics", "dpi",
            "rounds", "idleSeconds", "pairs")


class InvalidEvidence(ValueError):
    """Only include fixed, non-personal messages in the output."""


def require(condition, message):
    if not condition:
        raise InvalidEvidence(message)


def unique_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate field")
    return result


def number(value, *, integer=False, low=0, high=None):
    require(type(value) is int or (not integer and type(value) is float), "invalid number")
    require(math.isfinite(value) and value >= low and (high is None or value <= high),
            "sample outside expected range")


def percentile(values, percent):
    # Match the nearest-rank definition in Get-Percentile, including even counts.
    return sorted(values)[(len(values) * percent + 99) // 100 - 1]


def check_controls(report):
    require(type(report["schema"]) is int and report["schema"] == 1, "unknown schema")
    stamp = datetime.fromisoformat(report["capturedUtc"])
    require(stamp.utcoffset() == timedelta(0), "expected UTC capture time")
    build = re.fullmatch(r"10\.0\.(\d+)(?:\.\d+)?", report["windowsBuild"])
    require(build and int(build[1]) >= 22000, "expected a Windows 11 build")
    number(report["logicalProcessors"], integer=True, low=1)
    number(report["dpi"], integer=True, low=1)
    number(report["rounds"], integer=True, low=1, high=50)
    number(report["idleSeconds"], integer=True, low=1, high=600)
    number(report["pairs"], integer=True, low=10, high=100)
    cpu, graphics = report["cpu"], report["graphics"]
    require(isinstance(cpu, list) and cpu and all(isinstance(s, str) and s.strip() for s in cpu),
            "missing CPU information")
    require(isinstance(graphics, list) and graphics, "missing display information")
    found = False
    for gpu in graphics:
        for key in ("Name", "DriverVersion"):
            require(isinstance(gpu[key], str) and gpu[key].strip(), "missing driver information")
        # WMI may include additional adapters without an attached display.
        mode = [gpu[key] for key in ("CurrentHorizontalResolution", "CurrentVerticalResolution",
                                     "CurrentRefreshRate")]
        for value in mode:
            if value is not None:
                number(value, integer=True)
        found |= all(mode)
    require(found, "missing display resolution or refresh rate")


def read_samples(exe, source):
    with source.open("rb") as stream:
        raw = stream.read(MAX_BYTES + 1)
    require(len(raw) <= MAX_BYTES, "sample file too large")
    report = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_object)
    check_controls(report)
    with exe.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    require(digest == report["binarySha256"].lower(), "executable digest mismatch")
    runs = report["runs"]
    require(isinstance(runs, list) and len(runs) == report["rounds"], "incomplete rounds")
    toggles = []
    for index, run in enumerate(runs, 1):
        number(run["round"], integer=True, low=index, high=index)
        number(run["coldProfileMs"])
        number(run["idleCpuPct"], high=100)
        number(run["workingSetMaxMiB"])
        number(run["handlesMax"], integer=True, low=1)
        number(run["idleHandleDelta"], integer=True, low=-run["handlesMax"], high=run["handlesMax"])
        samples = run["toggleMs"]
        require(isinstance(samples, list) and len(samples) == 2 * report["pairs"],
                "incomplete toggle samples")
        for value in samples:
            number(value)
        number(run["toggleP95Ms"])
        require(run["toggleP95Ms"] == percentile(samples, 95), "round P95 mismatch")
        toggles.extend(samples)

    summary = dict(
        rounds=len(runs), toggleSamples=len(toggles),
        coldProfileMedianMs=percentile([r["coldProfileMs"] for r in runs], 50),
        idleCpuMedianPct=percentile([r["idleCpuPct"] for r in runs], 50),
        workingSetMaxMiB=max(r["workingSetMaxMiB"] for r in runs),
        handlesMax=max(r["handlesMax"] for r in runs),
        toggleP95Ms=percentile(toggles, 95),
    )
    default = (report["rounds"], report["idleSeconds"], report["pairs"]) == (5, 60, 20)
    return (dict(sha256=digest, summary=summary, defaultProtocol=default,
                 build=int(report["windowsBuild"].split(".")[2]),
                 idleHandleDeltas=[r["idleHandleDelta"] for r in runs]),
            {key: report[key] for key in CONTROLS})


def audit(exe, source, baseline=None):
    try:
        candidate, controls = read_samples(exe, source)
        if baseline is None:
            return dict(ok=True, candidate=candidate)
        prior, old_controls = read_samples(*baseline)
        changed = [key for key in CONTROLS if controls[key] != old_controls[key]]
        if changed:
            return dict(ok=False, reason="incomparable measurements", changed=changed)
        delta = {key: value - prior["summary"][key]
                 for key, value in candidate["summary"].items()
                 if key not in ("rounds", "toggleSamples")}
        return dict(ok=True, candidate=candidate, baseline=prior, delta=delta)
    except InvalidEvidence as error:
        return dict(ok=False, reason=str(error))
    except (OSError, ValueError, AttributeError, TypeError, KeyError, RecursionError, OverflowError):
        return dict(ok=False, reason="unreadable or malformed evidence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("samples", type=Path)
    parser.add_argument("--baseline", nargs=2, type=Path, metavar=("EXE", "SAMPLES"))
    args = parser.parse_args()
    result = audit(args.exe, args.samples, args.baseline)
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
