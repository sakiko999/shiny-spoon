"""Verify observed install, migration, rollback and uninstall steps for one signed pair."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re

from evidence import InvalidEvidence, check_case, check_shell, require, same_record
from recovery import fingerprint
from soak_evidence import integer, read_lines

MANAGER = Path(__file__).resolve().parents[2] / "packaging" / "Manage-SmoothDeck.ps1"
LEGACY = b'{"version":1,"pages":[{"id":"migration-probe"}]}'
MARKER = "SmoothDeck lifecycle fixture \u6d4b\u8bd5\n".encode("utf8")
MARKER_NAME = "user [1] \u6d4b\u8bd5.bin"
PHASES = ("start", "check-old", "check-new", "install", "seed", "backup", "bad-hash",
          "upgrade", "migrate", "rollback", "reinstall", "uninstall", "end")
ACTIONS = dict(install="Install", backup="Backup", upgrade="Upgrade", rollback="Rollback",
               reinstall="Upgrade", uninstall="Uninstall")


def version_key(version):
    match = re.fullmatch(r"(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})"
                         r"(?:-rc\.([1-9][0-9]{0,4}))?", version)
    require(match is not None, "invalid version format")
    parts = tuple(int(i) for i in match.groups() if i is not None)
    require(max(parts) <= 65535, "version out of range")
    return parts if len(parts) == 4 else parts + (65536,)


def assess(rows, trial, digest, publisher, version, tool_hash, observation_hash):
    require([row["phase"] for row in rows] == list(PHASES), "missing or reordered lifecycle step")
    by_phase = {row["phase"]: row for row in rows}
    start, end = rows[0], rows[-1]
    require(same_record(start["schema"], 1) and start["platform"] == "windows11"
            and integer(start["build"], 22000, 1_000_000), "wrong platform or schema")
    require(re.fullmatch("[0-9a-f]{64}", publisher) and start["publisher"] == publisher
            and start["sha256"] == digest and start["tool"] == tool_hash,
            "candidate, publisher or installer mismatch")
    previous = start["previous"]
    require(re.fullmatch("[0-9a-f]{64}", previous) and previous != digest
            and re.fullmatch("[0-9a-f]{32}", start["run"]) and re.fullmatch("[0-9a-f]{64}", start["host"]),
            "missing predecessor or host")
    earlier = by_phase["check-old"]["result"]["current"]["version"]
    require(version_key(earlier) < version_key(version), "predecessor is not an older version")
    old = dict(version=earlier, sha256=previous, publisher=publisher)
    new = dict(version=version, sha256=digest, publisher=publisher)
    check_shell(start["shell"])
    legacy = dict(version=1, page="migration-probe", marker=sha256(MARKER).hexdigest(),
                  sha256=sha256(LEGACY).hexdigest())
    migration = by_phase["migrate"]
    updated = migration["profile"]
    require(same_record(updated, dict(legacy, version=2, sha256=updated["sha256"]))
            and re.fullmatch("[0-9a-f]{64}", updated["sha256"]) and updated["sha256"] != legacy["sha256"]
            and migration["legacyBackup"] == legacy["sha256"], "lost original or migrated layout")
    require(migration["observations"] == observation_hash and check_case("trial", trial, digest) == start["build"]
            and trial[0]["run"] == start["run"] and same_record(trial[0]["shell"], start["shell"]),
            "different trial or desktop during migration")
    ids = set()
    original_tree = None
    elapsed = -1
    for i, row in enumerate(rows):
        phase = row["phase"]
        require(row["run"] == start["run"] and row["host"] == start["host"], "mixed runs or hosts")
        require(integer(row["elapsedMs"], 0, 3_600_000) and row["elapsedMs"] >= elapsed
                and integer(row["utcMs"], rows[i-1]["utcMs"] if i else 1_640_995_200_000, 4_102_444_800_000)
                and abs(row["utcMs"] - start["utcMs"] - row["elapsedMs"]) <= 2000,
                "invalid lifecycle timing")
        elapsed = row["elapsedMs"]
        require(row["startup"] is False and same_record(row["shell"], start["shell"]),
                "startup or desktop changed")
        require(same_record(row["code"], 1 if phase == "bad-hash" else 0), "wrong exit status")
        expected_file = None
        if phase in ("install", "seed", "backup", "bad-hash", "rollback"):
            expected_file = previous
        elif phase in ("upgrade", "migrate", "reinstall"):
            expected_file = digest
        require(row["installed"] == expected_file, "installed binary differs from expected")
        expected_profile = None if i < PHASES.index("seed") else legacy
        if phase == "migrate":
            expected_profile = updated
        require(same_record(row["profile"], expected_profile), "profile or sentinel did not survive")
        saved = None
        result = None
        if phase in ("check-old", "check-new"):
            result = dict(schema=1, action="Check", current=old if phase == "check-old" else new)
        if phase in ACTIONS:
            action = ACTIONS[phase]
            backup = row["result"]["backup"]
            require(re.fullmatch("[0-9a-f]{32}", backup["id"]) and backup["id"] not in ids,
                    "invalid or reused backup identifier")
            ids.add(backup["id"])
            if phase == "install":
                require(same_record(backup, dict(id=backup["id"], present=False)), "expected a clean install")
            else:
                saved = updated if phase == "rollback" else legacy
                require(set(backup) == {"id", "sha256", "entries", "bytes", "present"}
                        and backup["present"] is True and integer(backup["entries"], 2, 100000)
                        and integer(backup["bytes"], len(LEGACY) + len(MARKER))
                        and re.fullmatch("[0-9a-f]{64}", backup["sha256"]), "missing backup data")
                tree = (backup["sha256"], backup["entries"], backup["bytes"])
                if phase == "backup":
                    original_tree = tree
                elif phase == "rollback":
                    require(tree[0] != original_tree[0], "pre-rollback snapshot was not refreshed")
                else:
                    require(tree == original_tree, "legacy backup tree changed")
            result = dict(schema=1, action=action, backup=backup,
                          current=(new if expected_file == digest else old) if expected_file else None,
                          previous=old if action == "Upgrade" else None, profileRestored=phase == "rollback")
        require(same_record(row["saved"], saved) and same_record(row["result"], result),
                "unexpected action, snapshot or signature result")
    require(start["elapsedMs"] <= 2000 and end["elapsedMs"] >= 3000
            and migration["elapsedMs"] - by_phase["upgrade"]["elapsedMs"] >= 3000,
            "trial too short")
    return dict(build=start["build"], version=version, previousVersion=earlier, previousSha256=previous,
                startedMs=start["utcMs"], finishedMs=end["utcMs"], backups=len(ids),
                upgradedMs=by_phase["upgrade"]["utcMs"], migratedMs=migration["utcMs"])


def review_lifecycle(exe, root, publisher, version, manager=MANAGER):
    try:
        digest, installer = fingerprint(exe), fingerprint(manager)
        steps, steps_hash = read_lines(root / "steps.jsonl", len(PHASES))
        trial, obs_hash = read_lines(root / "trial" / "observations.jsonl", 32)
        summary = assess(steps, trial, digest, publisher, version, installer, obs_hash)
        require(fingerprint(exe) == digest and fingerprint(manager) == installer, "files changed during review")
        return dict(ok=True, sha256=digest, toolSha256=installer, stepsSha256=steps_hash,
                    observationsSha256=obs_hash, **summary)
    except InvalidEvidence as error:
        return dict(ok=False, reason=str(error))
    except (OSError, ValueError, KeyError, IndexError, TypeError, RecursionError, OverflowError, AttributeError):
        return dict(ok=False, reason="unreadable lifecycle evidence")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--publisher-sha256", required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    result = review_lifecycle(args.exe, args.directory, args.publisher_sha256.lower(), args.version)
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
