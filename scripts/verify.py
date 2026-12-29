"""Use the same checks locally and on GitHub runners."""
import os
from pathlib import Path
import subprocess
import sys

os.chdir(Path(__file__).resolve().parents[1])
os.environ.update(PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1")


def run(*cmd):
    print("+", *cmd, flush=True)
    subprocess.run(cmd, check=True)


run(sys.executable, "scripts/queue_tasks.py", "check")
run(sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-v")
run("cargo", "fmt", "--all", "--", "--check")
run("cargo", "test", "--locked", "-p", "deck-core")
target = [] if os.name == "nt" else ["--target", "x86_64-pc-windows-gnu"]
run("cargo", "clippy", "--locked", "--workspace", *target, "--", "-D", "warnings")
run("cargo", "build", "--locked", "--release", "-p", "deck-win", *target)
if os.name == "nt":
    run("target/release/smoothdeck.exe", "--version")
