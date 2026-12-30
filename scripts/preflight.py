"""Inspect Windows test prerequisites. This command does not run SmoothDeck or produce test evidence."""
import argparse
import ctypes
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import sys
import xml.etree.ElementTree as ET

sys.path.insert(0, str(Path(__file__).resolve().parent))
import acceptance as ac
import check_release as pe
from evidence import check_shell
from lifecycle import default_local, startup
from review_session import review_id
from session import locked
import shell_probe
from workspace import current_runtime

COMMON = ("native", "executable", "resources", "review", "standardUser", "explorer", "unlocked", "idle")
EXTRA = {
    "trial": ("oneScreen",), "recovery": (), "session": (), "display": ("mixedDpi",), "shortcut": (),
    "performance": ("oneScreen", "powershell"), "workspace": ("twoScreens",), "soak": (),
    "lifecycle": ("cleanProfile", "powershell", "certificatePair", "publisher"),
}
HELP = {
    "native": "Use Windows 11 with a 64-bit Python interpreter.",
    "executable": "Use an ordinary x64 SmoothDeck GUI executable named smoothdeck.exe.",
    "resources": "Verify the Windows version, privilege level and DPI resources.",
    "review": "Check the session directory, executable and SMOOTHDECK_REVIEW_ID in this terminal.",
    "standardUser": "Use a non-elevated test account.",
    "explorer": "Use an interactive Explorer desktop with taskbar, icons and per-monitor DPI.",
    "unlocked": "Unlock the Windows test session and check its WTS state.",
    "idle": "Close all SmoothDeck instances and wait for their watchers to exit.",
    "oneScreen": "Start with one active display.",
    "twoScreens": "Start with exactly two active displays.",
    "mixedDpi": "Start with active displays using different scale factors.",
    "powershell": "Make pwsh available. Confirm it is 64-bit PowerShell 7.2 or later.",
    "cleanProfile": "Use a fresh VM snapshot with default profile paths and no installation or startup entry.",
    "certificatePair": "Supply two different binaries with certificate tables via the EXE and --previous.",
    "publisher": "Use --session with a trusted publisher certificate digest.",
}
ERRORS = ac.ERRORS + (RuntimeError, ET.ParseError)


def requirements(state):
    return {name: [key for key in (*COMMON, *extra) if not state.get(key)] for name, extra in EXTRA.items()}


def summarize(shell, is_locked, standard, idle, clean, build):
    check_shell(shell)
    displays = shell["monitors"].values()
    dpi = sorted({m["dpi"][0] for m in displays})
    return dict(explorer=True, standardUser=standard, idle=idle, unlocked=not is_locked,
                oneScreen=len(displays) == 1, twoScreens=len(displays) == 2, mixedDpi=len(dpi) > 1,
                cleanProfile=clean, build=build, displayCount=len(displays), dpi=dpi)


def clean_profile():
    try:
        base = default_local()
        app = base / "Programs" / "SmoothDeck"
        return not startup() and not any(os.path.lexists(p) for p in (
            base/"SmoothDeck", base/"SmoothDeck.backups", app,
            app.with_name("SmoothDeck.staged"), app.with_name("SmoothDeck.retired")))
    except ERRORS:
        return False


def desktop(exe):
    # DPI awareness is scoped to this short-lived inspector process.
    shell_probe.require_vm()
    snapshot = shell_probe.snapshot()
    return summarize(snapshot, locked(), not ctypes.windll.shell32.IsUserAnAdmin(),
                     not shell_probe.hosts() and not shell_probe.processes(exe),
                     clean_profile(), sys.getwindowsversion().build)


def resources(exe):
    table = pe.windows_resources(exe)
    pe.check_manifest(table[pe.MANIFEST])
    pe.check_version(table[pe.VERSION], pe.project_version())
    return True


def inspect(exe, scenario="trial", session=None, previous=None):
    runtime = current_runtime()
    native = runtime == "windows11"
    # Unknown prerequisites also block a run, without claiming that this
    # account or desktop was observed on an unsupported host.
    state = dict.fromkeys(HELP)
    state.update(native=native, powershell=bool(shutil.which("pwsh")) if native else None)
    digest = None
    if native:
        try:
            state.update(desktop(exe))
        except (SystemExit, *ERRORS):
            pass

    try:
        program = ac.regular(exe, 64 << 20)
        layout = pe.image_layout(program)
        digest = sha256(program).hexdigest()
        state["executable"] = exe.name.casefold() == "smoothdeck.exe"
        if native:
            state["resources"] = resources(exe) and ac.fingerprint(exe) == digest
        env = review_id()
        if session is not None:
            plan = ac.load_session(exe, session)
            state["review"] = env == plan["reviewId"] and digest == plan["sha256"]
            state["publisher"] = bool(plan["publisherSha256"])
        else:
            # A standalone rehearsal is valid without an evidence ID.
            state["review"] = env is None
        state["certificatePair"] = False
        if previous and previous.suffix.lower() == ".exe" and layout.certificate:
            old = ac.regular(previous, 64 << 20)
            state["certificatePair"] = old != program and pe.image_layout(old).certificate is not None
    except ERRORS:
        pass
    missing = requirements(state)
    return dict(schema=1, ok=not missing[scenario], scenario=scenario, evidence=False, runtime=runtime,
                sha256=digest, checks=state, missing=missing, actions=[HELP[k] for k in missing[scenario]])


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--scenario", choices=EXTRA, default="trial")
    parser.add_argument("--session", type=Path, help="check this batch and the current terminal ID")
    parser.add_argument("--previous", type=Path, help="previous EXE for lifecycle rehearsal")
    args = parser.parse_args(argv)
    result = inspect(args.exe, args.scenario, args.session, args.previous)
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
