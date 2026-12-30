"""Prepare an offline Windows 11 review kit without running the candidate."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from zipfile import BadZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import acceptance as ac
import build_provenance as bp
import check_release
from distribution import BINARY, COMMON, ROOT, source, write_zip
import review_report
from verify_kit import verify_zip

# Profiles, VM observations, unrelated scripts and other build outputs stay local.
INPUTS = COMMON + (
    "Cargo.toml", "Cargo.lock", ".agent/tasks.json", "CHANGELOG.md", "ROADMAP.md",
    "docs/VM_REVIEW.md", "docs/RELEASE.md", "docs/ACCEPTANCE.md", "docs/RESEARCH.md",
    "docs/performance/README.md", "docs/performance/SOAK.md",
    "packaging/README.md",
    "scripts/queue_tasks.py", "scripts/check_release.py", "scripts/check_cli.py",
    "scripts/benchmark.ps1", "scripts/check_benchmark.py", "scripts/review_evidence.py",
    "scripts/review_report.py", "scripts/review.html", "scripts/acceptance.py",
    "scripts/distribution.py", "scripts/build_provenance.py", "scripts/release_gate.py",
    "scripts/verify_kit.py", "scripts/test_install.ps1",
    "tests/windows/README.md", "tests/windows/appearance.md", "tests/windows/cards.md",
    "tests/windows/overview.md", "tests/windows/lifecycle.md", "tests/windows/shell_probe.py",
    "tests/windows/trial.py", "tests/windows/recovery.py", "tests/windows/session.py",
    "tests/windows/shortcut.py", "tests/windows/display.py", "tests/windows/evidence.py",
    "tests/windows/workspace.py", "tests/windows/workspace_evidence.py", "tests/windows/review_session.py",
    "tests/windows/lifecycle.py", "tests/windows/lifecycle_evidence.py",
    "tests/windows/soak.py", "tests/windows/soak_evidence.py",
)


def prepare(exe, output, github_run=None):
    if Path.cwd().resolve() != ROOT:
        raise ValueError("run from the repository root")
    binary = ac.regular(exe, bp.MAX_ARCHIVE)
    digest = sha256(binary).hexdigest()
    version = check_release.project_version()
    if github_run is None:
        record = dict(schema=1, version=version, source="local", sha256=digest)
    else:
        revision = bp.clean_revision()
        program, record, _ = bp.fetch(github_run, revision)
        bp.validate(record, digest, version)
        bp.require(binary == program, "candidate differs from the selected Windows artifact")

    # Validate and pack exactly the same bytes, even during a concurrent rebuild.
    with tempfile.TemporaryDirectory(prefix="deck-resources-") as directory:
        copy = Path(directory) / "smoothdeck.exe"
        copy.write_bytes(binary)
        check_release.main(copy)

    files = {name: source(name) for name in INPUTS}
    # This document becomes the root README only in a signed distribution.
    files["packaging/README.md"] = files["packaging/README.md"].replace(b"](docs/", b"](../docs/")
    files[BINARY] = binary
    files["README.md"] = source("docs/REVIEW_README.md.in")
    files["BUILD.json"] = (json.dumps(record, indent=2, sort_keys=True) + "\n").encode("utf8")
    report = review_report.describe(json.loads(files[".agent/tasks.json"], object_pairs_hook=ac.unique_fields))
    page = review_report.render(report, digest, version, provenance=record)
    files["REVIEW.html"] = page.encode("utf8")
    if github_run is not None:
        bp.require(bp.clean_revision() == revision, "source checkout changed while preparing kit")
    output = ac.simple_path(output)
    checksum = write_zip(output, "SmoothDeck-review", files)
    verify_zip(output, checksum)
    return checksum


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path, help="new ZIP path")
    parser.add_argument("--github-run", type=int, help="verify an exact clean GitHub revision and CI bytes")
    args = parser.parse_args()
    try:
        digest = prepare(args.exe, args.output, args.github_run)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, BadZipFile) as error:
        parser.error(str(error))
    print(f"{digest}  {args.output.name}")


if __name__ == "__main__":
    main()
