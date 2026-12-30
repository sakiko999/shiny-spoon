"""One-shot signed SmoothDeck installation test in a pristine Windows 11 disposable VM."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
from uuid import uuid4

from evidence import require, same_record
from lifecycle_evidence import (LEGACY, MANAGER, MARKER, MARKER_NAME, PHASES, review_lifecycle,
                                version_key)
from recovery import Case, JOURNAL, fingerprint
from shell_probe import hosts, processes, require_vm, snapshot
from soak import machine_tag, write_row
from workspace import current_runtime

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from check_release import project_version, windows_resources, check_version, check_manifest, VERSION, MANIFEST


def default_local():
    get_path = c.windll.shell32.SHGetFolderPathW
    get_path.argtypes = (w.HWND, c.c_int, w.HANDLE, w.DWORD, w.LPWSTR)
    get_path.restype = c.c_long
    buffer = c.create_unicode_buffer(260)
    require(not get_path(None, 0x1c, None, 0, buffer), "cannot identify the LOCALAPPDATA directory")
    root = Path(buffer.value)
    require(root.is_absolute() and root == Path(os.environ.get("LOCALAPPDATA", ""))
            and not os.environ.get("SMOOTHDECK_HOME"), "use an unmodified default profile")
    return root


def startup():
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run") as key:
            winreg.QueryValueEx(key, "SmoothDeck")
        return True
    except FileNotFoundError:
        return False


def inspect_profile(directory):
    if not directory.exists():
        return None
    path = directory / "board.json"
    board = json.loads(path.read_bytes())
    require(not (directory / JOURNAL).exists() and not (directory / "workspace-state.json").exists(),
            "pending profile recovery")
    return dict(version=board["version"], page=board["pages"][0]["id"], sha256=fingerprint(path),
                marker=fingerprint(directory / MARKER_NAME))


def run_manager(ps, publisher, action, source=None, restore=False, reject=False):
    command = [ps, "-NoLogo", "-NoProfile", "-NonInteractive", "-File", MANAGER,
               "-Action", action, "-PublisherSha256", publisher]
    if source:
        path, digest = source
        command.extend(["-Source", path, "-ExpectedSha256", digest])
    if restore:
        command.append("-RestoreProfile")
    status = subprocess.run(command, capture_output=True, timeout=300)
    if reject:
        require(status.returncode == 1 and b"SHA-256 mismatch" in status.stderr,
                "wrong candidate digest did not trigger the expected rejection")
        return None
    if status.returncode != 0:
        print(status.stderr.decode("utf8", "replace"), file=sys.stderr)
        raise RuntimeError(f"manager operation {action} failed")
    summary = json.loads(status.stdout)
    require(summary["schema"] == 1 and summary["action"] == action, "unexpected management response")
    return summary


class Exercise:
    def __init__(self, args):
        self.base = default_local()
        self.output = args.directory.resolve()
        self.app = self.base / "Programs" / "SmoothDeck"
        self.profile = self.base / "SmoothDeck"
        self.backups = self.base / "SmoothDeck.backups"
        self.executable = self.app / "smoothdeck.exe"
        self.pin = args.publisher_sha256.lower()
        self.candidate = (args.exe.resolve(strict=True), args.sha256.lower())
        self.previous = (args.previous.resolve(strict=True), args.previous_sha256.lower())
        self.version = project_version()
        self.run = uuid4().hex
        self.ps = shutil.which("pwsh")
        self.baseline = snapshot()
        self.tool = fingerprint(MANAGER)

    def require_clean(self):
        require(self.ps and not c.windll.shell32.IsUserAnAdmin(), "use a normal Windows account with pwsh")
        require(not hosts() and not processes(self.executable) and not startup(), "use an empty desktop profile")
        require(re.fullmatch("[a-f0-9]{64}", self.pin), "need the trusted certificate fingerprint")
        require(self.candidate[1] != self.previous[1], "two different signed builds are required")
        for path, digest in (self.previous, self.candidate):
            require(path.is_file() and path.suffix.lower() == ".exe" and fingerprint(path) == digest,
                    "source digest does not match")
        resources = windows_resources(self.candidate[0])
        check_manifest(resources[MANIFEST])
        check_version(resources[VERSION], self.version)
        for directory in (self.app, self.profile, self.backups, self.app.with_name("SmoothDeck.staged"),
                          self.app.with_name("SmoothDeck.retired")):
            require(not os.path.lexists(directory) and not self.output.is_relative_to(directory),
                    "existing user files or unsafe output location. Revert to a clean VM snapshot")

    def record(self, stream, phase, result=None, **extra):
        require(not hosts() and not processes(self.executable) and not startup(),
                "unexpected autostart entry or process")
        shell = snapshot()
        require(same_record(shell, self.baseline), "native desktop changed")
        installed = fingerprint(self.executable) if self.app.exists() else None
        saved = None
        if result and result.get("backup") and result["backup"]["present"]:
            backup = result["backup"]
            require(re.fullmatch("[0-9a-f]{32}", backup["id"]), "invalid backup id")
            folder = self.backups / backup["id"]
            require(same_record(json.loads((folder / "snapshot.json").read_bytes()), backup),
                    "snapshot manifest mismatch")
            saved = inspect_profile(folder / "data")
        write_row(stream, phase=phase, elapsedMs=(time.monotonic_ns()-self.start)//1_000_000,
                  utcMs=time.time_ns()//1_000_000, run=self.run, host=machine_tag(self.run), shell=shell,
                  startup=False, installed=installed, profile=inspect_profile(self.profile), saved=saved,
                  result=result, code=1 if phase == "bad-hash" else 0, **extra)
        print(f"{PHASES.index(phase)+1}/{len(PHASES)} {phase}", flush=True)

    def manage(self, stream, phase, action, source=None, **options):
        require(fingerprint(MANAGER) == self.tool, "installer changed during test")
        report = run_manager(self.ps, self.pin, action, source, **options)
        self.record(stream, phase, report)
        return report

    def install(self, stream):
        self.start = time.monotonic_ns()
        self.record(stream, "start", schema=1, platform=current_runtime(), build=sys.getwindowsversion().build,
                    sha256=self.candidate[1], previous=self.previous[1], publisher=self.pin, tool=self.tool)
        old = self.manage(stream, "check-old", "Check", self.previous)
        new = self.manage(stream, "check-new", "Check", self.candidate)
        require(new["current"]["version"] == self.version
                and version_key(old["current"]["version"]) < version_key(self.version),
                "wrong release or previous build")
        self.manage(stream, "install", "Install", self.previous)
        self.profile.mkdir()
        (self.profile / "board.json").write_bytes(LEGACY)
        (self.profile / MARKER_NAME).write_bytes(MARKER)
        self.record(stream, "seed")
        self.manage(stream, "backup", "Backup")
        self.manage(stream, "bad-hash", "Upgrade", (self.candidate[0], self.previous[1]), reject=True)
        self.manage(stream, "upgrade", "Upgrade", self.candidate)
        require(fingerprint(self.executable) == self.candidate[1], "installed binary mismatch")
        # Keep all measurement files outside the profile being migrated.
        trial = Case(self.output, "trial", self.executable)
        trial.home = self.profile
        trial.run_id = self.run
        trial.journal = self.profile / JOURNAL
        trial.env = dict(os.environ)
        trial.run()
        self.record(stream, "migrate", observations=fingerprint(trial.logfile),
                    legacyBackup=fingerprint(self.profile / "board.json.1.bak"))
        self.manage(stream, "rollback", "Rollback", restore=True)
        self.manage(stream, "reinstall", "Upgrade", self.candidate)
        self.manage(stream, "uninstall", "Uninstall")
        require(not any(os.path.lexists(self.app.with_name(name)) for name in
                        ("SmoothDeck", "SmoothDeck.staged", "SmoothDeck.retired")), "leftover application files")
        self.record(stream, "end")

    def collect(self):
        self.require_clean()
        self.output.mkdir(parents=True, exist_ok=False)
        with (self.output / "steps.jsonl").open("xb") as stream:
            self.install(stream)
        return review_lifecycle(self.candidate[0], self.output, self.pin, self.version)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    parser.add_argument("--exercise-install", action="store_true", required=True)
    parser.add_argument("exe", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--publisher-sha256", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--previous-sha256", required=True)
    args = parser.parse_args(argv)
    if current_runtime() != "windows11":
        parser.error("requires native Windows 11 x64 on a clean disposable VM")
    require_vm()
    result = Exercise(args).collect()
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
