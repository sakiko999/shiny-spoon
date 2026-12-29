"""Check the recorded Windows scenarios and default benchmark for one executable.

This offline review never runs the executable, starts a test, or changes the
roadmap. A complete report still needs human review on the target platform.
"""
import argparse
import json
from pathlib import Path
import sys

# Load the same validators used by the individual commands. No review code
# or Python modules are loaded from the supplied evidence directories.
SCRIPTS = Path(__file__).resolve().parent
sys.path[:0] = [str(SCRIPTS), str(SCRIPTS.parent / "tests" / "windows")]
import check_benchmark
from evidence import SUITES, audit_records
from recovery import fingerprint


def review(exe, root, *, roots=None, samples=None):
    try:
        digest = fingerprint(exe)
    except OSError:
        return dict(schema=1, ok=False, reason="executable unavailable",
                    incomplete=[*SUITES, "performance"])
    roots = roots or {}
    suites = {}
    builds = set()
    for suite in SUITES:
        result = audit_records(digest, roots.get(suite, root), suite)
        suites[suite] = dict(ok=result["ok"], cases=result["cases"])
        builds.update(case["build"] for case in result["cases"].values() if case["ok"])

    performance = check_benchmark.audit(exe, samples or root / "samples.json")
    if performance["ok"]:
        report = performance["candidate"]
        if report["sha256"] != digest:
            performance = dict(ok=False, reason="executable changed during review")
        else:
            builds.add(report["build"])
            if not report["defaultProtocol"]:
                performance = dict(ok=False, reason="expected five 60-second rounds of 20 pairs")
    incomplete = [name for name, result in suites.items() if not result["ok"]]
    if not performance["ok"]:
        incomplete.append("performance")
    # Independent scenario runs may intentionally target different Windows
    # releases. Preserve this information rather than merging the build numbers.
    return dict(schema=1, ok=not incomplete, sha256=digest, incomplete=incomplete,
                sameWindowsBuild=not incomplete and len(builds) == 1, windowsBuilds=sorted(builds),
                suites=suites, performance=performance)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("root", type=Path, help="default directory containing case folders and samples.json")
    for suite in SUITES:
        parser.add_argument(f"--{suite}", type=Path, help=f"override {suite} run directory")
    parser.add_argument("--samples", type=Path, help="override benchmark samples.json file")
    args = parser.parse_args()
    roots = {name: getattr(args, name) for name in SUITES if getattr(args, name)}
    result = review(args.exe, args.root, roots=roots, samples=args.samples)
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
