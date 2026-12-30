"""Use the same checks locally and on GitHub runners."""
import os
from pathlib import Path
import shutil
import subprocess
import sys

os.chdir(Path(__file__).resolve().parents[1])
os.environ.update(PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1")


def run(*cmd):
    print("+", *cmd, flush=True)
    subprocess.run(cmd, check=True)


run(sys.executable, "scripts/queue_tasks.py", "check")
run(sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-v")
run(sys.executable, "-m", "unittest", "discover", "-s", "tests/windows", "-v")
if os.name == "nt" or shutil.which("pwsh"):
    run("pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-File", "scripts/test_install.ps1")
else:
    print("PowerShell transaction tests require pwsh 7.2+ and run on Windows CI", flush=True)
run(sys.executable, "scripts/check_notices.py")
run("cargo", "fmt", "--all", "--", "--check")
run("cargo", "test", "--locked", "-p", "deck-core")
if os.name == "nt":
    run("cargo", "test", "--locked", "-p", "deck-win")
target = [] if os.name == "nt" else ["--target", "x86_64-pc-windows-gnu"]
run("cargo", "clippy", "--locked", "--workspace", "--all-targets", *target, "--", "-D", "warnings")
run("cargo", "build", "--locked", "--release", "-p", "deck-win", *target)
build = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
if target:
    build /= target[-1]
exe = str(build / "release" / "smoothdeck.exe")
run(sys.executable, "scripts/check_release.py", exe)
if os.name == "nt":
    run(exe, "--version")
    run(sys.executable, "scripts/check_cli.py", exe)
