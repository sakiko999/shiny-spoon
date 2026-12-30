"""Validate one uninterrupted Windows 11 takeover day without launching the binary."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from statistics import median

from evidence import (InvalidEvidence, check_active, check_case, reject_constant,
                      require, same_record, unique_fields)
from recovery import fingerprint

INTERVAL_MS = 60_000
DAY_MS = 24 * 60 * INTERVAL_MS
COUNT = DAY_MS // INTERVAL_MS + 1
MAX_ROW = 32 * 1024
MIB = 1 << 20
# Per-counter trend floor and maximum tolerated net increase in hourly medians.
LIMITS = dict(privateBytes=(2*MIB, 64*MIB), workingSet=(16*MIB, 96*MIB),
              handles=(8, 128), gdi=(4, 64), user=(4, 64))
IDENTITY = {"host", "pid", "created", "watcher", "watcherCreated", "run"}
SAMPLE = IDENTITY | set(LIMITS) | {"kind", "index", "wall", "monotonic", "awake",
                                    "cpu100ns", "toggleUs", "responseUs", "desktop"}


def integer(value, low=0, high=(1 << 63)-1):
    return type(value) is int and low <= value <= high


def trend(values, name):
    # Discard the first hour. Compare medians so one transient allocation
    # or one aggressive Windows working-set trim cannot dominate the verdict.
    hourly = [median(values[i:i+60]) for i in range(60, COUNT-1, 60)]
    start, finish = median(hourly[:3]), median(hourly[-3:])
    growth = finish - start
    floor, limit = LIMITS[name]
    require(growth <= limit, f"{name} exceeds end-of-run growth limit")
    for region in (hourly, hourly[-8:]):
        rising = sum(a < b for a, b in zip(region, region[1:]))
        if rising * 5 >= 4 * (len(region) - 1):
            require(region[-1] - region[0] <= floor, f"{name} shows sustained growth")
    return dict(early=start, late=finish, growth=growth, peak=max(values))


def assess(rows, observations, digest, observation_hash):
    require(len(rows) == COUNT + 2, "expected 1441 samples with start and end records")
    first, *samples, last = rows
    require(first.keys() == IDENTITY | {"kind", "schema", "platform", "protocol",
                                        "build", "architecture", "sha256", "cpus"}
            and first["kind"] == "start" and same_record(first["schema"], 1)
            and first["platform"] == "windows11" and first["protocol"] == "takeover-24h"
            and same_record(first["architecture"], 64), "wrong platform, protocol or schema")
    require(integer(first["cpus"], 1, 4096) and integer(first["build"], 22000, 1_000_000),
            "invalid Windows environment")
    require(re.fullmatch("[a-f0-9]{32}", first["run"]) and re.fullmatch("[a-f0-9]{64}", first["host"]),
            "invalid run or machine identity")
    require(first["sha256"] == digest and same_record(last, dict(
        kind="end", run=first["run"], sha256=digest, count=COUNT, observations=observation_hash)),
        "missing completion, executable changed or recovery record mismatch")
    build = check_case("quit", observations, digest)
    log = {row["phase"]: row for row in observations}
    require(build == first["build"] and log["before"]["run"] == first["run"],
            "mixed execution or Windows build")
    require(DAY_MS <= (log["process-exit"]["seconds"] - log["isolated"]["seconds"]) * 1000
            <= DAY_MS + 120_000, "insufficient or inconsistent process lifetime")
    host = first["pid"]
    pids = [host, first["watcher"]]
    require(all(integer(pid, 1, 0xffffffff) for pid in pids) and host != pids[1]
            and set(log["active"]["processes"]) == set(pids)
            and log["active"]["hosts"] == [host], "wrong app or recovery watcher")
    start = samples[0]
    require(integer(start["wall"], 1_640_995_200_000, 4_102_444_800_000)
            and all(integer(first[key], start["wall"] - 120_000, start["wall"])
                    for key in ("created", "watcherCreated"))
            and first["created"] <= first["watcherCreated"], "creation time outside startup window")
    identity = {key: first[key] for key in IDENTITY}
    times = []
    previous = None
    for index, sample in enumerate(samples):
        require(sample.keys() == SAMPLE and sample["kind"] == "sample"
                and same_record(sample["index"], index), "missing or unexpected sample")
        require(same_record(identity, {k: sample[k] for k in IDENTITY}), "machine or process changed")
        for field in ("wall", "monotonic", "awake"):
            require(integer(sample[field]) and
                    abs(sample[field] - start[field] - index * INTERVAL_MS) <= 10_000,
                    "sampling interruption or clock jump")
            if previous:
                require(50_000 <= sample[field] - previous[field] <= 70_000,
                        "time between samples outside tolerance")
        require(sample["awake"] <= sample["monotonic"] + 1000, "invalid active uptime")
        check_active(sample["desktop"], log["before"]["shell"], False, host, pids)
        require(integer(sample["privateBytes"], 1) and integer(sample["workingSet"], 1)
                and integer(sample["handles"], 1, 1_000_000)
                and integer(sample["user"], 1, 65535) and integer(sample["gdi"], 0, 65535)
                and integer(sample["cpu100ns"], 1), "invalid resource counter")
        if previous:
            used = sample["cpu100ns"] - previous["cpu100ns"]
            elapsed = sample["monotonic"] - previous["monotonic"]
            require(0 <= used <= (elapsed + 1000) * 10000 * first["cpus"], "invalid process CPU time")
        require(integer(sample["responseUs"], 1, 2_000_000), "unresponsive desktop host")
        toggles = sample["toggleUs"]
        require(type(toggles) is list and len(toggles) == (0 if index % 5 else 2)
                and all(integer(t, 1, 3_000_000) for t in toggles), "missing or failed toggle pair")
        times.extend(toggles)
        previous = sample

    duration = samples[-1]["monotonic"] - start["monotonic"]
    require(duration >= DAY_MS and samples[-1]["wall"] - start["wall"] >= DAY_MS - 1000
            and samples[-1]["awake"] - start["awake"] >= DAY_MS - 1000, "less than 24 hours observed")
    require(samples[-1]["cpu100ns"] > start["cpu100ns"], "no activity observed")
    resources = {key: trend([s[key] for s in samples], key) for key in LIMITS}
    return dict(build=build, samples=len(samples), durationMs=duration, toggles=len(times),
                toggleP95Us=sorted(times)[(len(times)*95+99)//100-1],
                maxResponseUs=max(s["responseUs"] for s in samples), resources=resources,
                startedMs=start["wall"], lastSampleMs=samples[-1]["wall"])


def read_lines(path, max_lines):
    require(not path.is_symlink() and path.is_file(), "missing or redirected report")
    rows = []
    raw = sha256()
    with path.open("rb") as stream:
        while line := stream.readline(MAX_ROW + 1):
            require(len(line) <= MAX_ROW and len(rows) < max_lines and line.endswith(b"\n"),
                    "truncated or oversized records")
            raw.update(line)
            row = json.loads(line.decode("utf8"), object_pairs_hook=unique_fields, parse_constant=reject_constant)
            require(type(row) is dict, "expected a JSON object per line")
            rows.append(row)
    return rows, raw.hexdigest()


def review_soak(exe, root):
    try:
        digest = fingerprint(exe)
        samples, sample_hash = read_lines(root / "samples.jsonl", COUNT + 2)
        observations, observed = read_lines(root / "quit" / "observations.jsonl", 32)
        summary = assess(samples, observations, digest, observed)
        require(fingerprint(exe) == digest, "executable changed during review")
        return dict(ok=True, sha256=digest, samplesSha256=sample_hash, observationsSha256=observed, **summary)
    except InvalidEvidence as error:
        return dict(ok=False, reason=str(error))
    except (OSError, ValueError, KeyError, IndexError, TypeError, RecursionError, OverflowError, AttributeError):
        return dict(ok=False, reason="unreadable or invalid soak evidence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    result = review_soak(args.exe, args.directory)
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
