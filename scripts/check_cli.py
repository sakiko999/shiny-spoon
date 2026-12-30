"""Exercise the built Windows CLI on synthetic profiles without starting the desktop."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_release import project_version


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
    check(version == project_version(), "CLI version does not match Cargo.toml")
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


def check_workspace_plans(exe, root):
    examples = Path(__file__).resolve().parents[1] / "examples" / "workspaces"
    inventory = examples / "inventory.example.json"
    env = dict(os.environ, SMOOTHDECK_HOME=str(root / "unused-workspace-profile"))
    before = snapshot(root)
    for name, targets in (
        ("development", [[0, 0, 1190, 1040], [1190, 624, 1920, 1040], None]),
        ("gaming", [[0, 0, 1152, 1040], [-640, -60, 0, 800]]),
    ):
        proc = subprocess.run(
            [exe, "--workspace-plan", examples / (name + ".json"), inventory],
            env=env, check=True, capture_output=True, timeout=15,
        )
        plan = json.loads(proc.stdout)
        check(plan["operation"] == "preview", "expected an offline preview")
        check([step["target"] for step in plan["items"]] == targets, "workspace geometry drift")
        check(plan["pending"] == 0 and plan["success"], "planner has unexpected pending moves")
    invalid = subprocess.run(
        [exe, "--workspace-plan", inventory, inventory], env=env, capture_output=True, timeout=15,
    )
    check(invalid.returncode == 1, "inventory accepted as a workspace")
    check(before == snapshot(root), "offline planning wrote to the profile")


def check_cards(exe, root):
    examples = Path(__file__).resolve().parents[1] / "examples" / "extensions"
    home = root / "isolated cards"
    home.mkdir()
    board = home / "board.json"
    board.write_bytes(b'{"version":2,"pages":[]}')
    state = home / "cards-state.json"
    env = dict(os.environ, SMOOTHDECK_HOME=str(home), LOCALAPPDATA=str(root / "unused"))

    def run(*args, expected=0):
        result = subprocess.run([exe, *args], env=env, capture_output=True, timeout=15)
        check(result.returncode == expected, f"{args} returned {result.returncode}, expected {expected}")
        if expected == 0 and args[0].startswith("--cards-"):
            return json.loads(result.stdout)

    run("--theme-import", examples / "harbor.theme.json")
    original = snapshot(home)
    portable = root / "单文件 cards.json"
    empty = {"installed": False, "cards": 0, "tasks": 0}
    installed = {"installed": True, "cards": 5, "tasks": 3}
    check(run("--cards-list") == empty, "unexpected initial cards")
    run("--cards-install", expected=2)
    run("--cards-export", portable, expected=1)
    check(not portable.exists() and snapshot(home) == original, "listing or failed export wrote files")
    check(run("--cards-install", examples / "today.cards.json") == installed, "unexpected card summary")
    saved = json.loads(state.read_bytes())
    saved["checked"][0][1] = True
    state.write_text(json.dumps(saved), encoding="utf8")
    active = snapshot(home)
    check(run("--cards-list") == installed, "listing leaked a task or text")
    run("--cards-export", portable)
    exported = json.loads(portable.read_bytes())
    check(exported == saved["pack"], "export must only include the pack")
    check("rows" in exported["cards"][0]["icon"], "external icon was not embedded")
    run("--cards-export", portable, expected=1)
    run("--cards-export", home / "workspace-state.json", expected=1)
    bad = root / "bad.cards.json"
    for extra in ({"version": 0}, {"script": "never"}, {"checked": [[]]}, {"cards": []}):
        bad.write_text(json.dumps(dict(exported, **extra)), encoding="utf8")
        run("--cards-install", bad, expected=1)
    check(snapshot(home) == active, "invalid card request modified state")
    check(run("--cards-remove") == empty, "removal did not clear the pack")
    check(snapshot(home) == original, "removal changed unrelated files")
    check(run("--cards-install", portable) == installed, "export did not round trip")
    check(not any(json.loads(state.read_bytes())["checked"][0]), "import restored private checkmarks")
    state.write_bytes(b"damaged")
    damaged = snapshot(home)
    run("--cards-install", portable, expected=1)
    run("--cards-remove", expected=1)
    check(snapshot(home) == damaged, "corrupt cards overwritten")


def check_themes(exe, root):
    home = root / "theme profile"
    home.mkdir()
    board = home / "board.json"
    board.write_bytes(b'{"version":2,"pages":[]}')
    env = dict(os.environ, SMOOTHDECK_HOME=str(home), LOCALAPPDATA=str(root / "unused"))

    def run(*args, expected=0):
        result = subprocess.run([exe, *args], env=env, capture_output=True, timeout=15)
        check(result.returncode == expected, f"{args} returned {result.returncode}, expected {expected}")

    source = root / "蓝青.theme.json"
    export = root / "portable.theme.json"
    active = home / "theme-state.json"
    sample = dict(version=1, accent="#206DDA", text_percent=145, spacing_percent=85, motion="reduced")
    source.write_text(json.dumps(sample), encoding="utf-8-sig")
    initial = snapshot(home)
    run("--theme-import", expected=2)
    run("--theme-import", "--try", expected=2)
    run("--theme-restore", expected=1)
    run("--theme-export", board, expected=1)
    check(snapshot(home) == initial, "invalid theme command modified a layout")
    run("--theme-import", source)
    run("--theme-export", export)
    check(json.loads(export.read_bytes()) == sample, "export does not match the accepted theme")
    saved = snapshot(home)
    for invalid in (dict(sample, version=2), dict(sample, motion="script"), dict(sample, path="../")):
        source.write_text(json.dumps(invalid), encoding="utf8")
        run("--theme-import", source, expected=1)
        check(snapshot(home) == saved, "invalid import overwrote active or previous theme")
    run("--theme-restore")
    check(json.loads(active.read_bytes())["active"]["accent"] is None, "default theme not restored")
    run("--theme-restore")
    check(json.loads(active.read_bytes())["active"] == sample, "restore lost previous theme")
    run("--theme-reset")
    run("--theme-export", export, expected=1)
    check(json.loads(export.read_bytes()) == sample, "export overwrote an existing file")
    check(snapshot(home)[board.relative_to(home)] == initial[board.relative_to(home)], "theme touched layout")
    active.write_bytes(b"unreadable")
    damaged = snapshot(home)
    run("--theme-import", export, expected=1)
    check(snapshot(home) == damaged, "theme-state corruption was not preserved")


def check_profile_lock(exe, root):
    """Use only the temporary profile's scoped mutex. Never occupy the default desktop."""
    home = root / "PRIVATE-锁定 profile"
    other = root / "second"
    damaged = b"{broken"
    healthy = b'{"version":2,"pages":[]}'
    for folder in (home, other):
        folder.mkdir()
        (folder / "board.json").write_bytes(damaged)
        (folder / "board.json.1.bak").write_bytes(healthy)

    def run(folder, command, expected):
        env = dict(os.environ, SMOOTHDECK_HOME=str(folder), LOCALAPPDATA=str(root / "unused"))
        result = subprocess.run([exe, command], cwd=root, env=env, capture_output=True, timeout=15)
        check(result.returncode == expected, f"{command} failed profile isolation")
        return result

    # Reproduce the client's public instance naming convention independently.
    name = str(home.resolve(strict=True)).lower()
    if name.startswith("\\\\?\\unc\\"):
        name = "\\\\" + name[8:]
    else:
        name = name.removeprefix("\\\\?\\")
    key = 0xcbf29ce484222325
    for byte in name.encode("utf-8"):
        key = (key ^ byte) * 0x100000001b3 & 0xffffffffffffffff
    dll = ctypes.WinDLL("kernel32", use_last_error=True)
    create = dll.CreateMutexW
    create.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_wchar_p]
    create.restype = ctypes.c_void_p
    close = dll.CloseHandle
    close.argtypes = [ctypes.c_void_p]
    close.restype = ctypes.c_int
    ctypes.set_last_error(0)
    handle = create(None, False, f"Local\\SmoothDeckSingleInstance-{key:016x}")
    check(handle, "could not hold a temporary instance lock")
    try:
        check(ctypes.get_last_error() != 183, "temporary instance lock already exists")
        before = snapshot(root)
        for alias in (home, home.name, f"second/../{home.name}/", str(home).replace("\\", "/")):
            report = json.loads(run(alias, "--diagnose", 1).stdout)
            check(report["instance_running"] is True, "alias missed the active profile")
            result = run(alias, "--recover-layout", 1)
            check(b"Cannot lock" in result.stderr, "locked profile allowed a restore attempt")
            result = run(alias, "--theme-reset", 1)
            check(b"Cannot lock" in result.stderr, "locked profile accepted theme action")
            result = run(alias, "--cards-remove", 1)
            check(b"Cannot lock" in result.stderr, "locked profile accepted card removal")
            check(snapshot(root) == before, "locked profile changed")
        run(other, "--recover-layout", 0)
        check((other / "board.json").read_bytes() == healthy, "independent profile locked")
        check((home / "board.json").read_bytes() == damaged, "wrong profile restored")
    finally:
        check(close(handle), "could not release the temporary instance lock")
    run(home, "--recover-layout", 0)
    check((home / "board.json").read_bytes() == healthy, "lock was not released")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("run with Windows Python")
    with tempfile.TemporaryDirectory(prefix="deck-cli-") as directory:
        exe = args.exe.resolve(strict=True)
        exercise(exe, Path(directory))
        check_profile_lock(exe, Path(directory))
        check_themes(exe, Path(directory))
        check_workspace_plans(exe, Path(directory))
        check_cards(exe, Path(directory))
    print("CLI checks passed with isolated profiles and no desktop commands")


if __name__ == "__main__":
    main()
