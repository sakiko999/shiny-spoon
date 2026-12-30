"""Fetch the exact successful Windows artifact from the paired GitHub build. Read-only."""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import subprocess
import sys
from zipfile import BadZipFile, ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_release import project_version

ROOT = Path(__file__).resolve().parents[1]
REPOSITORY = "sakiko999/shiny-spoon"
REPO_ID = 1514906625
PLATFORMS = ("ubuntu-latest", "windows-latest")
ARTIFACT = "smoothdeck-windows-x64"
WORKFLOW = ".github/workflows/build.yml"
MAX_ARCHIVE = 64 << 20
TARGET = "x86_64-pc-windows-msvc"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def positive(number):
    return type(number) is int and 0 < number < 1 << 63


def clean_revision():
    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=ROOT)

    require(Path(git("rev-parse", "--show-toplevel").decode("utf8").strip()).resolve() == ROOT,
            "use the source checkout, not a nested copy of the tools")
    revision = git("rev-parse", "--verify", "HEAD").decode("ascii").strip()
    require(not git("status", "--porcelain", "--untracked-files=all"),
            "use a clean checkout of the exact GitHub commit and an external output directory")
    return revision


def verify_run(run_id, revision, run, jobs, assets):
    require(positive(run_id) and re.fullmatch("[0-9a-f]{40}", revision), "invalid source revision or run")
    require(run["id"] == run_id and run["head_sha"] == revision and run["path"] == WORKFLOW
            and run["event"] in ("workflow_dispatch", "push") and run["conclusion"] == "success"
            and run["status"] == "completed" and run["head_repository"]["full_name"] == REPOSITORY
            and run["repository"]["full_name"] == REPOSITORY and positive(run["run_attempt"]),
            "expected a successful build of the checked-out commit in the source repository")
    checks = {}
    for platform in PLATFORMS:
        matches = [job for job in jobs if job["name"] == f"verify ({platform})"]
        require(len(matches) == 1, "missing or duplicate verification job")
        job, = matches
        require(job["run_id"] == run_id and job["run_attempt"] == run["run_attempt"]
                and job["head_sha"] == revision and job["status"] == "completed"
                and job["conclusion"] == "success" and positive(job["id"]), "build job did not pass")
        passed = {s["name"] for s in job["steps"] if s["conclusion"] == "success"}
        require("Run python scripts/verify.py" in passed, "verification step did not pass")
        if platform == "windows-latest":
            require({"Generate SHA-256 checksum", "Upload smoothdeck.exe"} <= passed,
                    "incomplete Windows artifact steps")
        checks[platform] = job["id"]
    selected = [a for a in assets if a["name"] == ARTIFACT]
    require(len(selected) == 1, "expected one Windows x64 artifact")
    asset, = selected
    origin = asset["workflow_run"]
    require(origin["id"] == run_id and origin["head_sha"] == revision
            and origin["head_repository_id"] == origin["repository_id"] == REPO_ID
            and asset["expired"] is False and positive(asset["id"])
            and positive(asset["size_in_bytes"]) and asset["size_in_bytes"] <= MAX_ARCHIVE
            and re.fullmatch("sha256:[a-f0-9]{64}", asset["digest"] or ""), "unexpected or expired artifact")
    return dict(schema=1, source="github-actions", target=TARGET, repository=REPOSITORY, revision=revision,
                workflow=WORKFLOW, runId=run_id, runAttempt=run["run_attempt"], checks=checks,
                artifactId=asset["id"], artifactSha256=asset["digest"].partition(":")[2],
                artifactBytes=asset["size_in_bytes"])


def validate(document, digest, version):
    fields = {"schema", "source", "target", "repository", "revision", "workflow", "runId", "runAttempt",
              "checks", "artifactId", "artifactSha256", "artifactBytes", "sha256", "version"}
    require(type(document) is dict and set(document) == fields and type(document["schema"]) is int
            and document["schema"] == 1 and document["source"] == "github-actions"
            and document["repository"] == REPOSITORY and document["target"] == TARGET
            and document["workflow"] == WORKFLOW and document["version"] == version
            and document["sha256"] == digest and re.fullmatch("[0-9a-f]{64}", digest)
            and re.fullmatch("[0-9a-f]{40}", document["revision"])
            and re.fullmatch("[0-9a-f]{64}", document["artifactSha256"]),
            "incorrect build origin, target, version or executable")
    require(all(positive(document[key]) for key in ("runId", "runAttempt", "artifactId", "artifactBytes"))
            and document["artifactBytes"] <= MAX_ARCHIVE, "invalid artifact identity")
    checks = document["checks"]
    require(type(checks) is dict and set(checks) == set(PLATFORMS)
            and all(positive(v) for v in checks.values()) and len(set(checks.values())) == 2,
            "missing paired verification jobs")


def verify_archive(data, metadata):
    require(len(data) == metadata["artifactBytes"] and sha256(data).hexdigest() == metadata["artifactSha256"],
            "download does not match GitHub artifact digest")
    # Read known members by name. Never extract filenames supplied by the remote ZIP.
    binary, checksum = "smoothdeck.exe", "smoothdeck.exe.sha256"
    with ZipFile(BytesIO(data)) as archive:
        require(sorted(archive.namelist()) == [binary, checksum]
                and 0 < archive.getinfo(binary).file_size <= MAX_ARCHIVE
                and 0 < archive.getinfo(checksum).file_size <= 128, "unexpected archive contents")
        program = archive.read(binary)
        digest = sha256(program).hexdigest()
        require(archive.read(checksum).rstrip(b"\r\n") == f"{digest}  {binary}".encode("ascii"),
                "Windows checksum does not match the artifact")
    result = dict(metadata, version=project_version(), sha256=digest)
    validate(result, digest, project_version())
    return program, result


def api(path, raw=False):
    data = subprocess.check_output(["gh", "api", "--hostname", "github.com",
                                    f"repos/{REPOSITORY}/actions/{path}"], timeout=120)
    return data if raw else json.loads(data)


def fetch(run_id, revision):
    require(positive(run_id), "invalid build number")
    base = f"runs/{run_id}"
    run = api(base)
    jobs = api(base + "/jobs?filter=latest&per_page=100")
    artifacts = api(base + "/artifacts?per_page=100")
    require(len(jobs["jobs"]) == jobs["total_count"] and len(artifacts["artifacts"]) == artifacts["total_count"],
            "incomplete GitHub response")
    origin = verify_run(run_id, revision, run, jobs["jobs"], artifacts["artifacts"])
    data = api(f'artifacts/{origin["artifactId"]}/zip', raw=True)
    program, record = verify_archive(data, origin)
    return program, record, data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=int)
    parser.add_argument("directory", type=Path, help="new directory outside the checkout")
    args = parser.parse_args()
    try:
        require(not args.directory.resolve().is_relative_to(ROOT), "choose a directory outside the checkout")
        revision = clean_revision()
        program, record, archive = fetch(args.run, revision)
        require(revision == clean_revision(), "source checkout changed during download")
        args.directory.mkdir(parents=True, exist_ok=False)
        entries = {"smoothdeck.exe": program, "github-artifact.zip": archive,
                   "smoothdeck.exe.sha256": (record["sha256"] + "  smoothdeck.exe\n").encode("ascii"),
                   "BUILD.json": (json.dumps(record, indent=2, sort_keys=True) + "\n").encode("utf8")}
        for name, value in entries.items():
            with (args.directory / name).open("xb") as f:
                f.write(value)
        print(json.dumps(record, indent=2))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError, BadZipFile) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
