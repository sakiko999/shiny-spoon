"""Validate the roadmap and constrain unattended changes to new test files."""
import json
import re
import sys
from pathlib import Path

QUEUE = Path(".agent/tasks.json")
STAGES = ["M0", "0.4", "0.5", "0.6", "0.7-0.9", "1.0"]


def validate(tasks):
    if not tasks:
        raise ValueError("empty queue")
    seen = {}
    for task in tasks:
        key = task["id"]
        if key in seen or not re.fullmatch(r"[A-Z]+-[0-9]{3}", key):
            raise ValueError(f"duplicate or invalid ID {key}")
        if task["status"] not in ("ready", "blocked", "review", "done"):
            raise ValueError(key)
        if task["status"] in ("blocked", "review") and not task.get("evidence"):
            raise ValueError(f"{key} requires evidence")
        if task["priority"] not in range(4) or task["milestone"] not in STAGES:
            raise ValueError(key)
        if not re.fullmatch("L[0-4]", task["risk"]) or not task["accept"].strip():
            raise ValueError(key)
        if not isinstance(task["depends"], list) or not task["scope"]:
            raise ValueError(key)
        for path in task["scope"]:
            if not re.fullmatch(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*", path) or ".." in path:
                raise ValueError(path)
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


def install(task, data):
    if not allowed(task) or not 0 < len(data) <= 24000 or b"#[test]" not in data:
        raise ValueError("invalid test proposal")
    path = Path(task["scope"][0])
    if path.resolve() != path.absolute():
        raise ValueError("unexpected symlink")
    with path.open("xb") as output:
        output.write(data)


def main(args):
    tasks = json.loads(QUEUE.read_text(encoding="utf8"))
    validate(tasks)
    command, *rest = args
    if command == "report":
        if rest not in ([], ["--json"]):
            raise ValueError("expected report [--json]")
        show_report(tasks, bool(rest))
    elif command == "list":
        for t in tasks:
            print(t["milestone"], t["id"], t["status"], t["risk"], t["accept"])
    elif command in ("next", "auto"):
        t = pick(tasks, command == "auto")
        if t:
            print(json.dumps(t, ensure_ascii=False))
    elif command == "install":
        task = pick(tasks, True)
        if not task or task["id"] != rest[0]:
            raise ValueError("stale assignment")
        install(task, Path(rest[1]).read_bytes())
        # Takes effect only when the reviewed PR is merged.
        task["status"] = "done"
        task["evidence"] = task["scope"][0]
        QUEUE.write_text(json.dumps(tasks, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    elif command != "check":
        raise ValueError(command)


if __name__ == "__main__":
    main(sys.argv[1:])
