"""Manual Explorer takeover tests. Requires a clean interactive Windows 11 VM snapshot."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from review_session import review_id
from workspace import current_runtime
from shell_probe import hosts, owner, processes, require_vm, snapshot, visible, windows


CASES = ("trial", "quit", "restore", "early-crash", "stable-crash", "tree")
JOURNAL = "native_shell_state.json"


def fingerprint(exe):
    with exe.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def expected_journal(before):
    return dict(taskbar_state=before["appbar"], taskbar_hidden=True,
                desktop_icons_hidden=True, desktop_icons_were_visible=before["icons"],
                taskbar_visibility={key: bar["visible"] for key, bar in before["taskbars"].items()})


def takeover_active(state):
    primary = [info for info in state["monitors"].values() if info["primary"]]
    return (len(primary) == 1 and primary[0]["work"][3] < primary[0]["bounds"][3]
            and state["appbar"] & 1 == 1 and not state["icons"]
            and bool(state["taskbars"]) and not any(x["visible"] for x in state["taskbars"].values()))


def clean_exit(before, observation):
    return (observation["shell"] == before and not observation["hosts"]
            and not observation["processes"] and not observation["journal"])


def wait_until(condition, seconds, explanation):
    deadline = time.monotonic() + seconds
    while True:
        result = condition()
        if result:
            return result
        if time.monotonic() >= deadline:
            raise RuntimeError(explanation)
        time.sleep(0.2)


def terminate_test_process(app, tree):
    # Restrict fault injection to the exact process just started by this script.
    if app.poll() is not None or list(hosts()) != [app.pid]:
        raise RuntimeError("Lost exclusive ownership of the test host")
    if tree:
        taskkill = Path(os.environ["SystemRoot"]) / "System32" / "taskkill.exe"
        subprocess.run([taskkill, "/pid", str(app.pid), "/t", "/f"], check=True, timeout=15)
        return
    kernel = c.windll.kernel32
    kernel.OpenProcess.restype = w.HANDLE
    kernel.TerminateProcess.argtypes = (w.HANDLE, w.UINT)
    kernel.CloseHandle.argtypes = (w.HANDLE,)
    handle = kernel.OpenProcess(1, False, app.pid)  # PROCESS_TERMINATE
    if not handle:
        raise c.WinError()
    try:
        # Simulate a panic exit code to detect unexpected relaunch after 60 seconds.
        if app.poll() is not None or not kernel.TerminateProcess(handle, 101):
            raise RuntimeError("Could not terminate test process")
    finally:
        kernel.CloseHandle(handle)


class Case:
    def __init__(self, root, name, exe):
        self.name = name
        self.exe = exe
        self.home = root / name
        self.home.mkdir()
        self.logfile = self.home / "observations.jsonl"
        self.run_id = self.home.parent.name
        self.env = dict(os.environ, SMOOTHDECK_HOME=str(self.home))
        self.journal = self.home / JOURNAL
        self.before = snapshot()
        self.app = None
        self.started = time.monotonic()

    @property
    def trial(self):
        return self.name == "trial"

    def record(self, phase, **values):
        if phase == "before":
            values.update(runtime=current_runtime(), reviewId=review_id())
        event = dict(phase=phase, utcMs=time.time_ns() // 1_000_000, seconds=round(time.monotonic() - self.started, 3), **values)
        with self.logfile.open("a", encoding="utf8") as output:
            print(json.dumps(event, ensure_ascii=False), file=output)

    def observe(self):
        return dict(shell=snapshot(), processes=processes(self.exe),
                    hosts=sorted(hosts()), journal=self.journal.exists())

    def cli(self, option, env=None):
        subprocess.run([self.exe, option], env=env or self.env, timeout=20, check=True)

    def ready(self):
        if self.app.poll() is not None:
            raise RuntimeError("App exited during startup")
        if self.app.pid not in hosts() or not (self.home / "board.json").is_file():
            return False
        if not any(owner(h) == self.app.pid and visible(h) for h in windows("SmoothDeckDesktop")):
            return False
        observation = self.observe()
        if observation["hosts"] != [self.app.pid] or self.app.pid not in observation["processes"]:
            raise RuntimeError("Lost exclusive test host or process")
        if self.trial:
            if (observation["shell"] != self.before or observation["journal"]
                    or observation["processes"] != [self.app.pid]):
                raise RuntimeError("Trial changed Explorer or spawned a watcher")
        elif not (observation["journal"] and takeover_active(observation["shell"])
                  and len(observation["processes"]) == 2):
            return False
        return observation

    def start(self):
        if hosts() or processes(self.exe):
            raise RuntimeError("Close all existing SmoothDeck instances first")
        self.digest = fingerprint(self.exe)
        self.started = time.monotonic()
        self.record("before", version=1, case=self.name, run=self.run_id, sha256=self.digest,
                    shell=self.before, build=sys.getwindowsversion().build)
        options = ["--try"] if self.trial else []
        self.app = subprocess.Popen([self.exe, *options], env=self.env)
        active = wait_until(self.ready, 40, "App did not reach a stable desktop")
        saved = None if self.trial else json.loads(self.journal.read_bytes())
        self.record("active", saved=saved, **active)
        if not self.trial and saved != expected_journal(self.before):
            raise RuntimeError("Journal does not describe the original Explorer state")
        # A command from another isolated profile must not quit our instance.
        other = dict(self.env, SMOOTHDECK_HOME=str(self.home / "other"))
        self.cli("--quit", env=other)
        isolated = self.ready()
        if not isolated:
            raise RuntimeError("Cross-profile command affected the test instance")
        self.record("isolated", **isolated)

    def exercise(self):
        if self.name in ("trial", "quit", "restore"):
            if self.trial:
                for _ in range(10):
                    time.sleep(0.3)
                    if not self.ready():
                        raise RuntimeError("Lost trial host")
            self.cli("--restore" if self.name == "restore" else "--quit")
        elif self.name in ("early-crash", "stable-crash", "tree"):
            if self.name == "stable-crash":
                while time.monotonic() - self.started < 65:
                    if not self.ready():
                        raise RuntimeError("Unstable desktop before crash")
                    time.sleep(1)
                self.record("stable", **self.observe())
            elif self.name == "early-crash" and time.monotonic() - self.started >= 60:
                raise RuntimeError("Missed first-minute crash window")
            self.record("fault", tree=self.name == "tree")
            terminate_test_process(self.app, self.name == "tree")
        else:
            raise ValueError(self.name)

    def check_exit(self):
        status = self.app.wait(timeout=15)
        self.record("process-exit", code=status)
        if self.name in ("early-crash", "stable-crash"):
            if status != 101:
                raise RuntimeError("Did not observe simulated crash code")
        elif self.name == "tree":
            if not status:
                raise RuntimeError("Expected an abnormal process-tree exit")
        elif status:
            raise RuntimeError("Unexpected exit code")

        def recovered():
            observed = self.observe()
            return observed if clean_exit(self.before, observed) else None

        # Capture this BEFORE invoking --restore. A manual recovery cannot
        # make a broken watchdog pass.
        after = wait_until(recovered, 45, "Initial recovery failed")
        self.record("recovered-before-cleanup", **after)
        for _ in range(10):
            time.sleep(0.3)
            if not recovered():
                raise RuntimeError("Late restart or Explorer state drift")
        for index in (1, 2):
            self.cli("--restore")
            now = self.observe()
            self.record(f"idempotence-{index}", **now)
            if not clean_exit(self.before, now):
                raise RuntimeError("Repeated --restore changed the baseline")

    def cleanup(self):
        if self.app is not None and self.app.poll() is None:
            try:
                self.cli("--quit")
                self.app.wait(timeout=5)
            except (OSError, subprocess.SubprocessError):
                if self.app.poll() is None:
                    self.app.terminate()
                    self.app.wait(timeout=10)
        if self.journal.exists() and not self.trial:
            self.cli("--restore")

    def run(self):
        print(f"Running {self.name}", flush=True)
        try:
            self.start()
            self.exercise()
            self.check_exit()
            if fingerprint(self.exe) != self.digest:
                raise RuntimeError("Executable changed during the test")
            self.record("passed", sha256=self.digest)
        except BaseException as error:
            self.record("failed", reason=str(error))
            try:
                self.record("before-cleanup", **self.observe())
            except (RuntimeError, OSError) as probe_error:
                self.record("probe-failed", reason=str(probe_error))
            try:
                self.cleanup()
            except Exception as cleanup_error:
                self.record("cleanup-failed", reason=str(cleanup_error))
            print("FAIL: save observations and revert the VM snapshot", file=sys.stderr)
            raise
        print(f"PASS: {self.name}", flush=True)


def parse_args(description, *, trial_only=False):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    if not trial_only:
        parser.add_argument("--exercise-takeover", action="store_true", required=True)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    require_vm()
    exe = args.exe.resolve(strict=True)
    if exe.name.casefold() != "smoothdeck.exe":
        raise SystemExit("NOT RUN: use the SmoothDeck release executable")
    if hosts() or processes(exe):
        raise SystemExit("NOT RUN: use a clean VM with no existing SmoothDeck processes")
    root = Path(tempfile.mkdtemp(prefix="smoothdeck-vm-"))
    print(f"Evidence directory: {root}", flush=True)
    return root, exe


def main():
    root, exe = parse_args(__doc__)
    for name in CASES:
        Case(root, name, exe).run()


if __name__ == "__main__":
    main()
