"""Review observed workspace coordinates without starting SmoothDeck or any windows."""
import argparse
from datetime import datetime
import json
from pathlib import Path
import re

from evidence import InvalidEvidence, reject_constant, require, same_record, unique_fields
from recovery import fingerprint


def check_bounds(r):
    require(isinstance(r, list) and len(r) == 4 and all(type(v) is int and abs(v) <= 1_000_000 for v in r)
            and r[0] < r[2] and r[1] < r[3], "invalid physical bounds")
    return r


def status(row, operation, outcomes, pending=0, success=True, rollback=False):
    require(same_record(row["version"], 1) and row["operation"] == operation and
            row["success"] is success and same_record(row["pending"], pending) and
            [i["outcome"] for i in row["items"]] == outcomes, "unexpected workspace result")
    if not rollback:
        require(row["rollback"] == [], "unexpected rollback")
    return row["items"]


def check_unplug(t, window_id):
    displays = t["inventory"]["displays"]
    require(len(displays) == 2 and sum(d["primary"] is True for d in displays) == 1, "missing second display")
    ext = next(d for d in displays if not d["primary"])
    require(re.fullmatch("display-[0-9a-f]{16}", ext["id"]), "missing stable monitor identity")
    u = t["unplug"]
    require(len(u["displays"]) == 1 and u["displays"][0]["primary"] is True, "display did not disconnect")
    remaining = u["displays"][0]
    require(remaining["id"] != ext["id"], "wrong display disconnected")
    work = check_bounds(remaining["work"])
    for label, move, actual, d, fallback in (
        ("available", "placed", "on_secondary", ext, False),
        ("fallback", "applied", "observed", remaining, True),
    ):
        before = status(u[label], "preview", ["planned"])[0]
        after = status(u[move], "apply", ["moved"], pending=1)[0]
        x, y, right, bottom = check_bounds(d["work"])
        target = [x + (right - x + 1) // 2, y, right, bottom]
        for row in [before, after]:
            require(row["id"] == window_id and row["display"] == d["id"] and row["fallback"] is fallback
                    and same_record(row["target"], target), "wrong unplug placement")
        require(same_record(u[actual], target) and same_record(after["observed"], target), "lost window")
    require(len(u["accessible"]) == 2, "missing windows after disconnect")
    for r in u["accessible"]:
        check_bounds(r)
        require(r[0] < work[2] and r[2] > work[0] and r[1] < work[3] and r[3] > work[1],
                "offscreen after monitor loss")
    for phase in ("rescued", "restored"):
        outcome = u[phase]["items"][0]["outcome"]
        require(outcome in ("changed", "unchanged", "restored"), "unplug did not recover")
        item = status(u[phase], "restore", [outcome])[0]
        require(item["id"] == window_id, "wrong window recovered")


def check(data, digest, *, simulated=False):
    if not simulated:
        require(data["runtime"] == "windows11" and data["simulation"] is False, "Windows 11 native run required")
        require(type(data["os_build"]) is int and data["os_build"] >= 22000, "wrong OS build")
    require(same_record(data["version"], 1) and data["sha256"] == digest and
            re.fullmatch("[0-9a-f]{64}", digest), "wrong executable")
    start, finish = (datetime.fromisoformat(data[k]) for k in ("started", "finished"))
    require(start.utcoffset() is not None and finish.utcoffset() is not None and start < finish, "bad times")
    t = data["test"]
    inventory = t["inventory"]
    require(same_record(inventory["version"], 1), "wrong inventory schema")
    displays = inventory["displays"]
    primary = [d for d in displays if d["primary"] is True]
    require(len(primary) == 1, "missing primary display")
    x, y, right, bottom = check_bounds(primary[0]["work"])
    mid = x + (right - x + 1) // 2
    target = [[x, y, mid, bottom], [mid, y, right, bottom]]
    initial = [check_bounds(w["bounds"]) for w in inventory["windows"]]
    ids = [w["id"] for w in inventory["windows"]]
    require(len(ids) == 2 and len(set(ids)) == 2 and initial[0] != initial[1] and
            all(re.fullmatch("window-[0-9a-f]{16}", i) for i in ids), "expected unique window pair")
    require(same_record(t["offline"], t["preview"]), "offline/live preview mismatch")
    plans = status(t["preview"], "preview", ["planned", "planned"])
    moves = status(t["applied"], "apply", ["moved", "moved"], pending=2)
    restore = status(t["restored"], "restore", ["restored", "restored"])
    require(same_record(t["observed"], target) and same_record(t["after_restore"], initial), "window readback drift")
    require(same_record(t["workspace"]["version"], 1) and len(t["workspace"]["placements"]) == 2,
            "bad workspace fixture")
    for i, rule in enumerate(t["workspace"]["placements"]):
        process = inventory["windows"][i]["process"]
        require(rule["display"] == "primary" and rule["window"] == ids[i] and rule["process"] == process
                and same_record(rule["frame"], [i * 5000, 0, (i + 1) * 5000, 10000]), "unexpected placement rule")
        for item in (plans[i], moves[i]):
            require(item["id"] == ids[i] and item["process"] == process and item["fallback"] is False
                    and same_record(item["before"], initial[i]) and same_record(item["target"], target[i]),
                    "wrong fixture selected")
        require(same_record(moves[i]["observed"], target[i]) and restore[1-i]["id"] == ids[i] and
                same_record(restore[1-i]["observed"], initial[i]), "wrong restoration")
    missing = status(t["stale"], "preview", ["missing"])[0]
    require(missing["id"] is None and missing["target"] is None, "stale target accepted")
    manual = t["manual"]
    require(len(manual) == 2 and check_bounds(manual[0]) != target[0] and same_record(manual[1], target[1]),
            "manual adjustment missing")
    undo = status(t["manual_undo"], "restore", ["restored", "changed"])
    require([i["id"] for i in undo] == ids[::-1] and undo[1]["target"] is None and
            same_record(t["after_manual"], [manual[0], initial[1]]), "manual edits overwritten")
    partial = status(t["partial"], "apply", ["moved", "failed"], success=False, rollback=True)
    require([i["id"] for i in partial] == ids and check_bounds(partial[1]["observed"]) != target[1] and
            same_record([i["target"] for i in partial], target), "missing partial failure")
    rollback = t["partial"]["rollback"]
    require([i["outcome"] for i in rollback] == ["restored"] * 2 and [i["id"] for i in rollback] == ids[::-1]
            and same_record([i["observed"] for i in rollback][::-1], t["after_manual"])
            and same_record(t["after_partial"], t["after_manual"]), "rollback did not preserve positions")
    if not simulated or "unplug" in t:
        check_unplug(t, ids[1])


def review_workspace(path, digest, *, simulated=False):
    try:
        require(not path.is_symlink() and path.is_file() and path.stat().st_size <= 262144, "invalid workspace file")
        with path.open("rb") as stream:
            raw = stream.read(262145)
        require(len(raw) <= 262144, "workspace file too large")
        data = json.loads(raw, object_pairs_hook=unique_fields, parse_constant=reject_constant)
        check(data, digest, simulated=simulated)
        return {"ok": True, "native": not simulated, "build": data["os_build"], "finished": data["finished"]}
    except InvalidEvidence as exc:
        return {"ok": False, "reason": str(exc)}
    except (OSError, ValueError, AttributeError, TypeError, KeyError, IndexError, RecursionError,
            OverflowError, StopIteration):
        return {"ok": False, "reason": "invalid workspace observations"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--simulation", action="store_true", help="inspect partial lab runs without release credit")
    args = parser.parse_args()
    result = review_workspace(args.report, fingerprint(args.exe), simulated=args.simulation)
    print(json.dumps(result))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
