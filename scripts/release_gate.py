"""Check a final signed build, private evidence and human approval. Never sign or publish."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from zipfile import BadZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import acceptance as ac
import build_provenance as bp
import check_release as pe
import queue_tasks
from check_release import project_version
from distribution import BINARY, COMMON, source, write_zip
from evidence import require, same_record
from lifecycle import run_manager
from lifecycle_evidence import version_key
from workspace import current_runtime

ERRORS = ac.ERRORS + (subprocess.SubprocessError, RuntimeError, BadZipFile, ET.ParseError)
CHECKS = ("version", "resources", "signature", "origin", "acceptance", "files", "roadmap", "approval")


def verify_resources(path, version):
    data = pe.windows_resources(path) if os.name == "nt" else pe.cross_resources(path)
    pe.check_manifest(data[pe.MANIFEST])
    pe.check_version(data[pe.VERSION], version)
    return True


def verify_signature(path, digest, version, publisher):
    require(current_runtime() == "windows11", "requires native Windows 11")
    ps = shutil.which("pwsh")
    require(ps, "requires PowerShell 7.2+")
    result = run_manager(ps, publisher, "Check", (path, digest))
    return same_record(result["current"], dict(sha256=digest, version=version, publisher=publisher))


def origin(directory, expected, program, version):
    record = ac.read_json(directory / "BUILD.json", 8192)
    bp.validate(record, record["sha256"], version)
    require(record["artifactSha256"] == expected and record["revision"] == bp.clean_revision(),
            "expected independent GitHub archive digest and matching clean source")
    data = ac.regular(directory / "github-artifact.zip", bp.MAX_ARCHIVE)
    unsigned, actual = bp.verify_archive(data, record)
    require(same_record(actual, record), "incorrect unsigned artifact record")
    pe.require_same_program(unsigned, program)
    return record


def roadmap_ready(raw):
    tasks = json.loads(raw, object_pairs_hook=ac.unique_fields, parse_constant=ac.reject_constant)
    queue_tasks.validate(tasks)
    # Earlier milestone sign-offs must be complete. The final sign-off
    # itself is deliberately separate from the frozen source revision.
    return (any(t["id"] == "RELEASE-001" for t in tasks) and
            all(t["status"] == "done" or (t["milestone"] == "1.0" and t["status"] == "review")
                for t in tasks))


def approved(path, request, latest):
    data = ac.read_json(path, 8192)
    if not (ac.text_field(data["approvedBy"], 120) and
            re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,7})?(?:Z|\+00:00)",
                         data["approvedUtc"]) and
            latest <= ac.from_iso(data["approvedUtc"]) <= ac.now_ms()):
        return False
    return same_record(data, dict(request, decision="approved", approvedBy=data["approvedBy"],
                                  approvedUtc=data["approvedUtc"]))


class Result:
    def __init__(self, checks, version, digest, pending=None, files=None, missing=None):
        incomplete = [key for key, ok in checks.items() if not ok]
        self.report = dict(schema=1, ok=not incomplete, version=version, sha256=digest,
                           checks=checks, incomplete=incomplete)
        if missing:
            self.report["missingEvidence"] = missing
        self.template = pending
        self._files = files if not incomplete else None
        self._hash = pending["filesSha256"] if self._files else None

    def write_package(self, output):
        require(self._files and ac.tree_hash(self._files) == self._hash,
                "incomplete release review or changed files")
        return write_zip(ac.simple_path(output), "SmoothDeck", self._files)


def evaluate(exe, session=None, publisher=None, original=None, archive_digest=None, approval=None):
    """Check independent conditions and bind the exact snapshots to the approval."""
    checks = dict.fromkeys(CHECKS, False)
    version = digest = None
    try:
        version = project_version()
        program = ac.regular(exe, bp.MAX_ARCHIVE)
        digest = sha256(program).hexdigest()
        layout = pe.image_layout(program)
    except ERRORS:
        return Result(checks, version, digest)
    try:
        checks["version"] = "-" not in version and version_key(version) >= version_key("1.0.0")
    except ERRORS:
        pass

    pin = (publisher or "").lower()
    trusted = bool(re.fullmatch("[0-9a-f]{64}", pin))
    with tempfile.TemporaryDirectory(prefix="deck-gate-") as folder:
        path = Path(folder) / "smoothdeck.exe"
        path.write_bytes(program)
        try:
            checks["resources"] = verify_resources(path, version)
        except ERRORS:
            pass
        if trusted and layout.certificate:
            try:
                checks["signature"] = verify_signature(path, digest, version, pin)
            except ERRORS:
                pass
        if path.read_bytes() != program:
            return Result(dict.fromkeys(CHECKS, False), version, digest)

    if original and archive_digest:
        try:
            record = origin(original, archive_digest.lower(), program, version)
            checks["origin"] = True
        except ERRORS:
            pass
    missing = []
    if session:
        try:
            plan = ac.load_session(exe, session)
            status = ac.audit(exe, session)
            missing = status["incomplete"]
            checks["acceptance"] = (trusted and plan["publisherSha256"] == pin and status["ok"]
                                    and not missing and status["sha256"] == digest
                                    and same_record(plan, ac.load_session(exe, session)))
        except ERRORS:
            pass

    try:
        files = {name: source(name) for name in COMMON}
        readme = source("packaging/README.md").replace(b"](../docs/", b"](docs/")
        files.update({"README.md": readme, BINARY: program})
        raw = source(".agent/tasks.json")
        checks["roadmap"] = roadmap_ready(raw)
        queue = sha256(raw).hexdigest()
        checks["files"] = all(files.values()) and ac.regular(exe, bp.MAX_ARCHIVE) == program
        if checks["origin"]:
            checks["origin"] = record["revision"] == bp.clean_revision()
    except ERRORS:
        checks["files"] = False
    pending = None
    if all(ok for key, ok in checks.items() if key != "approval"):
        pending = dict(schema=1, version=version, sha256=digest, publisherSha256=pin,
                       reviewId=plan["reviewId"], evidenceSha256=status["evidenceSha256"],
                       filesSha256=ac.tree_hash(files), queueSha256=queue, revision=record["revision"],
                       runId=record["runId"], artifactSha256=record["artifactSha256"],
                       buildSha256=sha256(json.dumps(record, sort_keys=True).encode()).hexdigest(),
                       unsignedSha256=record["sha256"], decision="pending", approvedBy="", approvedUtc="")
        if approval:
            try:
                checks["approval"] = approved(approval, pending, status["latestMs"])
            except ERRORS:
                pass
    return Result(checks, version, digest, pending, files if pending else None, missing)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--session", type=Path, help="private acceptance session directory")
    parser.add_argument("--publisher-sha256", help="trusted signing certificate digest")
    parser.add_argument("--build-dir", type=Path, help="original build_provenance.py output")
    parser.add_argument("--artifact-sha256", help="independently verified GitHub ZIP digest")
    parser.add_argument("--approval", type=Path, help="completed private review record")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--prepare-approval", type=Path, help="new pending request file")
    action.add_argument("--package", type=Path, help="new distribution ZIP, only after approval")
    args = parser.parse_args(argv)
    if args.approval and args.prepare_approval:
        parser.error("use a separate invocation to supply approval")
    try:
        result = evaluate(args.exe, args.session, args.publisher_sha256, args.build_dir,
                          args.artifact_sha256, args.approval)
        report = result.report
        if args.prepare_approval and result.template:
            ac.new_document(args.prepare_approval, result.template)
            report["requestCreated"] = True
        if args.package and report["ok"]:
            report["packageSha256"] = result.write_package(args.package)
    except ERRORS:
        report = dict(schema=1, ok=False, reason="cannot read inputs or create a new output")
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report["ok"] or report.get("requestCreated") else 1


if __name__ == "__main__":
    raise SystemExit(main())
