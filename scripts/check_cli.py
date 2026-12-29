"""Exercise the built Windows CLI on synthetic profiles without starting the desktop."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def snapshot(root):
    return {
        p.relative_to(root): None if p.is_dir() else (p.stat().st_mtime_ns, p.read_bytes())
        for p in root.rglob("*")
    }


def exercise(exe, root):
    home = root / "PRIVATE-试用 profile"
    env = dict(os.environ, SMOOTHDECK_HOME=str(home), LOCALAPPDATA=str(root / "unused"))

    def run(*args, expected):
        result = subprocess.run([exe, *args], env=env, capture_output=True, timeout=15)
        check(result.returncode == expected, f"{args} returned {result.returncode}, expected {expected}")
        return result

    def diagnose(code, primary, action, *, shell="clear", backup=None, unsaved=0):
        before = snapshot(root)
        result = run("--diagnose", expected=code)
        check(snapshot(root) == before, "diagnosis wrote to the profile")
        check(not result.stderr and b"PRIVATE" not in result.stdout, "unexpected diagnostic output")
        report = json.loads(result.stdout)
        check(report["schema"] == 1 and report["ok"] is (code == 0), "invalid status")
        check(report["version"] == version and not report["instance_running"], "unexpected instance")
        check(report["shell"] == shell, "unexpected journal status")
        layout = report["layout"]
        check(layout["primary"] == primary and layout["action"] == action, "wrong layout status")
        check(layout["recover_from"] == backup and layout["unsaved"] == unsaved, "wrong candidates")
        return layout["backups"]

    def refuse_recovery():
        before = snapshot(root)
        run("--recover-layout", expected=1)
        check(snapshot(root) == before, "refused recovery changed the profile tree")

    version_line = run("--version", expected=0).stdout.decode("ascii").strip()
    check(version_line.startswith("SmoothDeck "), "missing version")
    version = version_line.split()[-1]
    check(b"--diagnose" in run("--help", expected=0).stdout, "missing diagnostic help")
    run("--diagnose", "extra", expected=2)
    diagnose(0, "missing", "first_run")
    check(not home.exists(), "diagnosis created a profile")
    refuse_recovery()
    home.mkdir()
    board = home / "board.json"
    legacy = b'{"version":1,"pages":[{"id":"PRIVATE-name"}]}'
    board.write_bytes(legacy)
    diagnose(0, "legacy", "migrate_on_start")
    refuse_recovery()

    damaged = b"{PRIVATE-unreadable"
    board.write_bytes(damaged)
    (home / "board.json.1.bak").write_bytes(damaged)
    (home / "board.json.2.bak").write_bytes(legacy)
    backups = diagnose(1, "invalid", "recover_layout", backup=2)
    check(backups == ["invalid", "legacy", "missing"], "wrong backup order")
    before = snapshot(root)
    run("--recover-layout", expected=0)
    after = snapshot(root)
    archive = (home / "board.json.damaged.1").relative_to(root)
    check(after.keys() == before.keys() | {archive}, "recovery created unrelated files")
    for name, details in before.items():
        if name != board.relative_to(root):
            check(after[name] == details, "recovery changed a backup or unrelated file")
    check(board.read_bytes() == legacy, "recovery did not use the advertised snapshot")
    check((home / "board.json.damaged.1").read_bytes() == damaged, "damaged bytes lost")
    diagnose(1, "legacy", "migrate_on_start")  # broken history still needs attention

    newer = b'{"version":4444,"pages":"PRIVATE-future"}'
    board.write_bytes(newer)
    diagnose(1, "newer", "upgrade_required")
    refuse_recovery()
    check(board.read_bytes() == newer, "recovery overwrote a newer profile")

    board.write_bytes(b'{"version":2,"pages":[]}')
    (home / "board.json.1.bak").unlink()
    diagnose(0, "valid", "none")
    refuse_recovery()
    (home / "board.json.unsaved.1").write_bytes(legacy)
    journal = home / "native_shell_state.json"
    journal.write_bytes(
        b'{"taskbar_state":2,"taskbar_hidden":true,"desktop_icons_hidden":false,'
        b'"desktop_icons_were_visible":true,"taskbar_visibility":{"PRIVATE-screen":true}}'
    )
    diagnose(1, "valid", "none", shell="pending_restore", unsaved=1)
    journal.write_bytes(damaged)
    diagnose(1, "valid", "none", shell="invalid", unsaved=1)
    check(not (root / "unused" / "SmoothDeck").exists(), "ignored the profile override")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("run with Windows Python")
    with tempfile.TemporaryDirectory(prefix="deck-cli-") as directory:
        exercise(args.exe.resolve(strict=True), Path(directory))
    print("CLI checks passed with isolated profiles and no desktop commands")


if __name__ == "__main__":
    main()
