"""Read-only review of SmoothDeck VM logs. Never launches the binary."""
import argparse
import json
import math
from pathlib import Path

from display import aligned, primary
from recovery import CASES, clean_exit, expected_journal, fingerprint, takeover_active

SUITES = {"recovery": CASES, "session": ("session",), "display": ("display",),
          "shortcut": ("shortcut", "conflict")}
EXTRA = {
    "session": ["before-restart", "after-restart", "locked", "after-unlock"],
    "display": ["initial", "disconnected", "reconnected"],
    "shortcut": ["shortcut-claimed", "shortcut-released"],
}
MAX_LOG = 1024 * 1024
CRASH = ("early-crash", "stable-crash")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def phases(name):
    sequence = ["before", "active", "isolated"]
    if name == "conflict":
        sequence.insert(1, "warning-before-takeover")
    sequence.extend(EXTRA.get(name, []))
    if name == "stable-crash":
        sequence.append("stable")
    if name in (*CRASH, "tree"):
        sequence.append("fault")
    sequence.extend(["process-exit", "recovered-before-cleanup",
                     "idempotence-1", "idempotence-2", "passed"])
    if name == "conflict":
        sequence.append("owner-released")
    return sequence


def check_shell(shell):
    monitors, bars = shell["monitors"], shell["taskbars"]
    require(type(shell["icons"]) is bool and type(shell["appbar"]) is int, "shell flags")
    require(sum(m["primary"] is True for m in monitors.values()) == 1, "primary monitor")
    for screen in monitors.values():
        for area in (screen["bounds"], screen["work"]):
            require(len(area) == 4 and all(type(v) is int for v in area)
                    and area[0] < area[2] and area[1] < area[3], "monitor rectangle")
        require(len(screen["dpi"]) == 2 and all(type(v) is int and v > 0 for v in screen["dpi"]),
                "monitor DPI")
    require(set(bars) <= set(monitors) and
            sum(b["kind"] == "Shell_TrayWnd" for b in bars.values()) == 1, "primary taskbar")
    require(all(type(b["visible"]) is bool for b in bars.values()), "taskbar visibility")


def check_active(row, before, trial, host):
    pids = row["processes"]
    require(row["hosts"] == [host] and host in pids and type(host) is int
            and all(type(pid) is int and pid > 0 for pid in pids)
            and len(pids) == len(set(pids)) == (1 if trial else 2), "unexpected host or processes")
    require(row["journal"] is (not trial), "journal presence")
    check_shell(row["shell"])
    if trial:
        require(row["shell"] == before, "trial affected Explorer")
    else:
        require(takeover_active(row["shell"]), "incomplete takeover")


def check_transitions(name, log, before, host):
    if name == "session":
        for phase in ("before-restart", "after-restart", "after-unlock"):
            row = log[phase]
            check_active(row, before, False, host)
            require(type(row["explorer_pid"]) is int and row["explorer_pid"] > 0, "Explorer PID")
            tray = row["tray"]
            require(len(tray) == 4 and all(type(v) is int for v in tray)
                    and tray[0] < tray[2] and tray[1] < tray[3], "missing tray rectangle")
            require(row["saved"] == expected_journal(before), "journal replaced during session")
        require(log["before-restart"]["explorer_pid"] != log["after-restart"]["explorer_pid"],
                "no Explorer restart observed")
    elif name == "display":
        require(len({m["dpi"][0] for m in before["monitors"].values()}) > 1, "mixed DPI required")
        for phase in EXTRA["display"]:
            row = log[phase]
            shell = row["shell"]
            check_shell(shell)
            require(aligned(primary(shell), row["windows"]), "stale window positions or DPI")
            if phase == "disconnected":
                require(len(shell["monitors"]) < len(before["monitors"])
                        and primary(shell)["dpi"] != primary(before)["dpi"], "no primary DPI change")
            else:
                require(shell == before, "trial changed desktop")
    elif name == "conflict":
        warning = log["warning-before-takeover"]
        require(warning["shell"] == before and warning["journal"] is False,
                "warning after takeover")


def check_case(name, rows, digest):
    """Validate the measurements again, including recovery before any cleanup."""
    require(any(name in cases for cases in SUITES.values()) and [r["phase"] for r in rows] == phases(name),
            "missing, unexpected or out-of-order phase")
    previous = 0
    for row in rows:
        seconds = row["seconds"]
        require(type(seconds) in (int, float) and math.isfinite(seconds) and seconds >= previous,
                "inconsistent timing")
        previous = seconds
    log = {row["phase"]: row for row in rows}
    start = log["before"]
    require(type(start["version"]) is int and start["version"] == 1 and start["case"] == name,
            "different scenario or log format")
    require(isinstance(start["run"], str) and start["run"], "missing run identifier")
    require(start["sha256"] == log["passed"]["sha256"] == digest, "different executable")
    require(type(start["build"]) is int and start["build"] >= 22000, "Windows build")
    before = start["shell"]
    check_shell(before)
    trial = name in ("trial", "display")
    host = log["active"]["hosts"][0] if log["active"]["hosts"] else None
    for phase in ("active", "isolated", "stable"):
        if phase in log:
            check_active(log[phase], before, trial, host)
    require(log["active"]["saved"] == (None if trial else expected_journal(before)),
            "journal does not match the initial desktop")
    check_transitions(name, log, before, host)
    if "fault" in log:
        require(log["fault"]["tree"] is (name == "tree"), "unexpected fault type")
    if name == "early-crash":
        require(log["fault"]["seconds"] < 60, "late first-minute termination")
    if name == "stable-crash":
        require(log["stable"]["seconds"] >= 65, "insufficient stable runtime")
    code = log["process-exit"]["code"]
    require(type(code) is int and (code != 0 if name == "tree" else code == (101 if name in CRASH else 0)),
            "unexpected exit code")
    for phase in ("recovered-before-cleanup", "idempotence-1", "idempotence-2"):
        row = log[phase]
        require(row["hosts"] == row["processes"] == [] and row["journal"] is False
                and clean_exit(before, row), f"incomplete recovery at {phase}")
    return start["build"]


def review(path, name, digest):
    # Keep paths, window labels, process IDs and raw failure messages out of summaries.
    try:
        with path.open("rb") as stream:
            data = stream.read(MAX_LOG + 1)
        if len(data) > MAX_LOG:
            return dict(ok=False, reason="oversized observations")
        rows = [json.loads(line) for line in data.decode("utf8").splitlines()]
    except FileNotFoundError:
        return dict(ok=False, reason="missing observations")
    except (OSError, ValueError, RecursionError):
        return dict(ok=False, reason="unreadable observations")
    try:
        return dict(ok=True, build=check_case(name, rows, digest), run=rows[0]["run"])
    except (AttributeError, IndexError, KeyError, TypeError, OverflowError, RecursionError):
        return dict(ok=False, reason="invalid observation structure")
    except ValueError as error:
        return dict(ok=False, reason=str(error))


def audit(exe, root, suite="recovery"):
    return audit_records(fingerprint(exe), root, suite)


def audit_records(digest, root, suite):
    cases = {name: review(root / name / "observations.jsonl", name, digest) for name in SUITES[suite]}
    runs = {(case["build"], case.pop("run")) for case in cases.values() if case["ok"]}
    if len(runs) > 1:
        for case in cases.values():
            if case["ok"]:
                case.update(ok=False, reason="mixed VM runs or Windows builds")
    return dict(ok=all(case["ok"] for case in cases.values()), suite=suite, sha256=digest, cases=cases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("root", type=Path, help="suite evidence directory")
    parser.add_argument("--suite", choices=SUITES, default="recovery")
    args = parser.parse_args()
    result = audit(args.exe, args.root, args.suite)
    print(json.dumps(result, indent=2))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
