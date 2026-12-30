"""Validate the roadmap and constrain unattended changes to new test files."""
import json
import os
import re
import shutil
import stat
import sys
import tempfile
from pathlib import Path

QUEUE = Path(".agent/tasks.json")
STAGES = ["M0", "0.4", "0.5", "0.6", "0.7-0.9", "1.0"]


def validate(tasks):
    if not isinstance(tasks, list) or not tasks:
        raise ValueError("expected a nonempty task list")
    seen = {}
    test_targets = {}
    for task in tasks:
        if not isinstance(task, dict):
            raise ValueError("expected a task object")
        for field in ("id", "status", "accept", "risk", "milestone"):
            if not isinstance(task.get(field), str) or not task[field].strip():
                raise ValueError(f"invalid {field} field")
        key = task["id"]
        if key in seen or not re.fullmatch(r"[A-Z]+-[0-9]{3}", key):
            raise ValueError(f"duplicate or invalid ID {key}")
        if task["status"] not in ("ready", "blocked", "review", "done"):
            raise ValueError(f"{key}: invalid status")
        if not isinstance(task.get("evidence", ""), str):
            raise ValueError(f"{key}: invalid evidence")
        if task["status"] in ("blocked", "review") and not task.get("evidence", "").strip():
            raise ValueError(f"{key} requires evidence")
        if type(task.get("priority")) is not int or task["priority"] not in range(4):
            raise ValueError(f"{key}: invalid priority")
        if task["milestone"] not in STAGES or not re.fullmatch("L[0-4]", task["risk"]):
            raise ValueError(f"{key}: invalid milestone or risk")
        for field in ("depends", "scope"):
            values = task.get(field)
            if (not isinstance(values, list) or not all(isinstance(v, str) for v in values)
                    or len(set(values)) != len(values)):
                raise ValueError(f"{key}: invalid {field}")
        if not task["scope"]:
            raise ValueError(f"{key}: empty scope")
        for path in task["scope"]:
            if (not re.fullmatch(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*", path)
                    or ".." in path or "." in path.split("/")):
                raise ValueError(f"{key}: invalid scope path {path}")
        if allowed(task):
            target = task["scope"][0]
            if target in test_targets:
                raise ValueError(f"{key}: new test also assigned to {test_targets[target]}")
            test_targets[target] = key
        # Topological ordering rules out cycles and missing prerequisites.
        for dep in task["depends"]:
            if dep not in seen or STAGES.index(seen[dep]["milestone"]) > STAGES.index(task["milestone"]):
                raise ValueError(f"{key}: missing or forward dependency {dep}")
            if task["status"] == "done" and seen[dep]["status"] != "done":
                raise ValueError(f"{key}: unfinished dependency")
        seen[key] = task


def allowed(task):
    return (task["risk"] == "L1" and len(task["scope"]) == 1 and
            bool(re.fullmatch(r"crates/deck-core/tests/[a-z0-9_]+\.rs", task["scope"][0])))


def active_stage(tasks):
    return min((t["milestone"] for t in tasks if t["status"] != "done"),
               key=STAGES.index, default=None)


def candidates(tasks):
    stage = active_stage(tasks)
    done = {t["id"] for t in tasks if t["status"] == "done"}
    ready = [t for t in tasks if t["milestone"] == stage and t["status"] == "ready"
             and set(t["depends"]) <= done]
    return sorted(ready, key=lambda t: t["priority"])


def pick(tasks, auto=False):
    return next((t for t in candidates(tasks) if not auto or allowed(t)), None)


def queue_report(tasks):
    """Explain the same stage and dependency gates used by next and auto."""
    stage = active_stage(tasks)
    current = sorted((t for t in tasks if t["milestone"] == stage),
                     key=lambda t: t["priority"])
    done = {t["id"] for t in tasks if t["status"] == "done"}
    waiting = {}
    for task in current:
        missing = [dep for dep in task["depends"] if dep not in done]
        if missing:
            waiting[task["id"]] = missing
    eligible = candidates(tasks)
    return {
        "stage": stage,
        "counts": {status: sum(t["status"] == status for t in current)
                   for status in ("done", "ready", "review", "blocked")},
        "next": eligible[0]["id"] if eligible else None,
        "auto": next((t["id"] for t in eligible if allowed(t)), None),
        "eligible": [t["id"] for t in eligible],
        "reviewable": [t["id"] for t in current
                       if t["status"] == "review" and t["id"] not in waiting],
        "blocked": {t["id"]: t["evidence"] for t in current if t["status"] == "blocked"},
        "waiting": waiting,
    }


def show_report(tasks, as_json):
    report = queue_report(tasks)
    if as_json:
        print(json.dumps(report, ensure_ascii=True, indent=2))
        return
    if not report["stage"]:
        print("All milestones complete.")
        return
    print("Milestone", report["stage"], "|",
          "  ".join(f"{count} {status}" for status, count in report["counts"].items()))
    print("Next supervised task", report["next"] or "-")
    print("Next unattended test", report["auto"] or "-")
    print("Eligible", ", ".join(report["eligible"]) or "-")
    print("Ready for review", ", ".join(report["reviewable"]) or "-")
    for key, evidence in report["blocked"].items():
        print(key, "blocked by", evidence)
    for key, missing in report["waiting"].items():
        print(key, "waiting for", ", ".join(missing))


def review_plan(tasks):
    """Simulate accepting complete review batches within the current stage only."""
    stage = active_stage(tasks)
    done = {t["id"] for t in tasks if t["status"] == "done"}
    remaining = sorted((t for t in tasks if t["milestone"] == stage and t["status"] == "review"),
                       key=lambda t: t["priority"])
    groups = []
    while remaining:
        group = [t for t in remaining if set(t["depends"]) <= done]
        if not group:
            break
        groups.append(group)
        done.update(t["id"] for t in group)
        remaining = [t for t in remaining if t["id"] not in done]
    waiting = {t["id"]: [dep for dep in t["depends"] if dep not in done] for t in remaining}
    return {"stage": stage, "groups": groups, "waiting": waiting}


def show_review_plan(tasks, as_json):
    plan = review_plan(tasks)
    if as_json:
        print(json.dumps(plan, ensure_ascii=True, indent=2))
        return
    if not plan["stage"]:
        print("All milestones complete.")
        return
    print("Milestone", plan["stage"], "| review groups", len(plan["groups"]))
    if plan["groups"]:
        print("Only group 1 is currently reviewable. Later groups assume earlier approvals.")
    for index, group in enumerate(plan["groups"], 1):
        print("\nGroup", index, "|", len(group), "tasks")
        for task in group:
            print(task["id"], task["risk"], "| depends on", ", ".join(task["depends"]) or "-")
            print("  Scope    ", ", ".join(task["scope"]))
            print("  Accept   ", task["accept"])
            print("  Evidence ", task["evidence"])
    for key, missing in plan["waiting"].items():
        print(key, "still waiting for", ", ".join(missing))


def local_path(path):
    """Normalize the checkout root (Windows 8.3 names) but no child redirects."""
    if path.anchor or ".." in path.parts:
        return False
    root = Path.cwd().resolve()
    if path.resolve() != root / path:
        return False
    part = root
    for name in path.parts:
        part /= name
        try:
            info = part.lstat()
        except FileNotFoundError:
            return part == root / path  # The new test need not exist yet.
        if (stat.S_ISLNK(info.st_mode)
                or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            return False
    return True


def install(task, data):
    if not allowed(task) or not 0 < len(data) <= 24000 or b"#[test]" not in data:
        raise ValueError("invalid test proposal")
    data.decode("utf8")
    if b"\x00" in data:
        raise ValueError("test proposal contains NUL")
    path = Path(task["scope"][0])
    if not path.parent.is_dir() or not local_path(path):
        raise ValueError("missing test directory or unexpected symlink")
    output = path.open("xb")
    identity = None
    try:
        with output:
            identity = os.fstat(output.fileno())
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
    except OSError:
        if (identity and path.exists() and local_path(path)
                and os.path.samestat(path.stat(), identity) and data.startswith(path.read_bytes())):
            path.unlink()
        raise
    return path, identity


def replace_queue(tasks, original):
    """Commit the manifest via a flushed sibling, preserving the checkout mode."""
    validate(tasks)
    encoded = (json.dumps(tasks, ensure_ascii=False, indent=2) + "\n").encode("utf8")
    output = tempfile.NamedTemporaryFile(dir=QUEUE.parent, prefix=".queue-", delete=False)
    temp = Path(output.name)
    try:
        with output:
            output.write(encoded)
            output.flush()
            os.fsync(output.fileno())
        shutil.copymode(QUEUE, temp)
        if QUEUE.read_bytes() != original:
            raise ValueError("queue changed during installation")
        os.replace(temp, QUEUE)
    finally:
        temp.unlink(missing_ok=True)


def apply_proposal(tasks, task, proposal, original):
    if not local_path(QUEUE):
        raise ValueError("unexpected queue symlink")
    with proposal.open("rb") as source:
        data = source.read(24001)
    path, identity = install(task, data)
    try:
        # Only this candidate revision advances. Main changes after review and merge.
        task["status"] = "done"
        task["evidence"] = task["scope"][0]
        replace_queue(tasks, original)
    except (OSError, ValueError):
        # A different file or an intervening user edit must survive a failed commit.
        if (path.exists() and local_path(path)
                and os.path.samestat(path.stat(), identity) and path.read_bytes() == data):
            path.unlink()
        raise


def main(args):
    original = QUEUE.read_bytes()
    tasks = json.loads(original.decode("utf8"))
    validate(tasks)
    command, *rest = args
    if command == "report":
        if rest not in ([], ["--json"]):
            raise ValueError("expected report [--json]")
        show_report(tasks, bool(rest))
    elif command == "review-plan":
        if rest not in ([], ["--json"]):
            raise ValueError("expected review-plan [--json]")
        show_review_plan(tasks, bool(rest))
    elif command == "list":
        for t in tasks:
            print(t["milestone"], t["id"], t["status"], t["risk"], t["accept"])
    elif command in ("next", "auto"):
        t = pick(tasks, command == "auto")
        if t:
            print(json.dumps(t, ensure_ascii=False))
    elif command == "install":
        task = pick(tasks, True)
        if len(rest) != 2:
            raise ValueError("expected install ID proposal.rs")
        if not task or task["id"] != rest[0]:
            raise ValueError("stale assignment")
        apply_proposal(tasks, task, Path(rest[1]), original)
    elif command != "check":
        raise ValueError(command)


if __name__ == "__main__":
    # Piped output on Windows may default to a legacy code page. The queue
    # and its machine-readable output always contain UTF-8.
    sys.stdout.reconfigure(encoding="utf8")
    sys.stderr.reconfigure(encoding="utf8")
    try:
        main(sys.argv[1:])
    except (OSError, ValueError) as error:
        raise SystemExit(f"queue_tasks: {error}") from error
