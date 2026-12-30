"""Use the same checks locally and on GitHub runners."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from zipfile import ZipFile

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

# Exercise the actual release executable as packaged. The temporary kit is
# built offline and never submitted as a verified GitHub artifact.
with tempfile.TemporaryDirectory(prefix="deck-review-") as temp:
    from prepare_review import prepare
    from verify_kit import verify_zip

    package = Path(temp) / "review.zip"
    digest = prepare(Path(exe), package)
    with ZipFile(package) as z:
        z.extractall(temp)
    kit = Path(temp) / "SmoothDeck-review"
    result = verify_zip(package, digest, kit)
    print(f'Checked {result["files"]} files in the extracted review kit', flush=True)
    subprocess.run([sys.executable, "-B", "scripts/check_release.py", "target/release/smoothdeck.exe"],
                   cwd=kit, check=True)
    if os.name == "nt":
        subprocess.run([sys.executable, "-B", "scripts/check_cli.py", "target/release/smoothdeck.exe"],
                       cwd=kit, check=True)
