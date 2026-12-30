"""GitHub artifact fixtures. Tests require no GitHub session or network."""
from copy import deepcopy
from hashlib import sha256
from io import BytesIO
import unittest
from zipfile import ZipFile

import build_provenance as bp

COMMIT = "c"*40
RUN = 109
PROGRAM = b"byte fixture"


def artifact(program=PROGRAM, digest=None, extra=False):
    output = BytesIO()
    with ZipFile(output, "w") as archive:
        archive.writestr("smoothdeck.exe", program)
        checksum = sha256(program).hexdigest() if digest is None else digest
        archive.writestr("smoothdeck.exe.sha256", checksum + "  smoothdeck.exe")
        if extra:
            archive.writestr("../private", b"not allowed")
    return output.getvalue()


def origin(data):
    run = dict(id=RUN, status="completed", conclusion="success", path=".github/workflows/build.yml",
               head_repository=dict(full_name=bp.REPOSITORY), event="workflow_dispatch",
               head_sha=COMMIT, run_attempt=1, repository=dict(full_name=bp.REPOSITORY))
    jobs = []
    for i, name in enumerate(bp.PLATFORMS, 1):
        steps = ["Run python scripts/verify.py"]
        if name == "windows-latest":
            steps += ["Generate SHA-256 checksum", "Upload smoothdeck.exe"]
        jobs.append(dict(id=i, name=f"verify ({name})", head_sha=COMMIT, status="completed",
                         conclusion="success", run_id=RUN, run_attempt=1,
                         steps=[dict(name=s, conclusion="success") for s in steps]))
    assets = [dict(name=bp.ARTIFACT, id=18, expired=False, size_in_bytes=len(data),
                   digest="sha256:" + sha256(data).hexdigest(), workflow_run=dict(
                       id=RUN, head_sha=COMMIT, repository_id=bp.REPO_ID, head_repository_id=bp.REPO_ID))]
    return run, jobs, assets


class Origin(unittest.TestCase):
    def test_metadata_checks_both_runs_repo_and_artifact(self):
        data = artifact()
        run, jobs, assets = origin(data)
        metadata = bp.verify_run(RUN, COMMIT, run, jobs, assets)
        exe, document = bp.verify_archive(data, metadata)
        self.assertEqual(exe, PROGRAM)
        bp.validate(document, sha256(exe).hexdigest(), bp.project_version())
        for key, bad in {"revision": "main", "runId": True, "source": "local", "sha256": "5"*64,
                         "repository": "fork", "checks": {"windows-latest": 1},
                         "version": "0.0.0"}.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                bp.validate(dict(document, **{key: bad}), sha256(exe).hexdigest(), bp.project_version())
        for key, bad in {"event": "pull_request", "head_sha": "1"*40, "head_repository": {"full_name": "elsewhere"},
                         "path": ".github/workflows/unrelated.yml", "conclusion": "failure"}.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                bp.verify_run(RUN, COMMIT, dict(run, **{key: bad}), jobs, assets)
        wrong = deepcopy(jobs)
        wrong[1]["steps"][-1]["conclusion"] = "skipped"
        for broken in (wrong, jobs[:1], jobs*2, [jobs[1], dict(jobs[0], run_attempt=2)]):
            with self.assertRaises(ValueError):
                bp.verify_run(RUN, COMMIT, run, broken, assets)
        for broken in ([], assets*2, [dict(assets[0], expired=True)], [dict(assets[0], digest="")]):
            with self.assertRaises(ValueError):
                bp.verify_run(RUN, COMMIT, run, jobs, broken)

    def test_no_extraction_or_acceptance_of_mixed_archives(self):
        good = artifact()
        meta = bp.verify_run(RUN, COMMIT, *origin(good))
        with self.assertRaises(ValueError):
            bp.verify_archive(good[:-1] + b"x", meta)
        for bad in (artifact(extra=True), artifact(digest="0"*64), artifact(b"")):
            with self.assertRaises(ValueError):
                bp.verify_archive(bad, bp.verify_run(RUN, COMMIT, *origin(bad)))
