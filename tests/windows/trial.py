"""Run only in a disposable, interactive Windows 11 VM, from the project root."""
import argparse
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def snapshot():
    user = c.windll.user32
    find = user.FindWindowExW
    find.argtypes = (w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR)
    find.restype = w.HWND
    user.IsWindowVisible.argtypes = (w.HWND,)
    user.GetWindowThreadProcessId.argtypes = (w.HWND, c.POINTER(w.DWORD))

    def windows(name, parent=None):
        previous = None
        while handle := find(parent, previous, name, None):
            yield handle
            previous = handle

    def visible(handle):
        return bool(user.IsWindowVisible(handle))

    bar = next(windows("Shell_TrayWnd"), None)
    icons = next((view for cls in ("Progman", "WorkerW") for root in windows(cls)
                  for desktop in windows("SHELLDLL_DefView", root)
                  for view in windows("SysListView32", desktop)), None)
    area = w.RECT()
    if not bar or not icons or not user.SystemParametersInfoW(48, 0, c.byref(area), 0):
        raise RuntimeError("Interactive Explorer desktop and work area required")
    owner = w.DWORD()
    host = next(windows("SmoothDeckHost"), None)
    if host:
        user.GetWindowThreadProcessId(host, c.byref(owner))
    state = dict(taskbar=visible(bar), icons=visible(icons),
                 work_area=[area.left, area.top, area.right, area.bottom],
                 dpi=user.GetDpiForSystem(), monitors=user.GetSystemMetrics(80))
    return state, owner.value


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    if sys.platform != "win32" or sys.getwindowsversion().build < 22000:
        raise SystemExit("NOT RUN: interactive Windows 11 required")
    exe = str(args.exe.resolve(strict=True))
    before, owner = snapshot()
    if owner or before["monitors"] != 1:
        raise SystemExit("NOT RUN: use a clean single-monitor VM with no SmoothDeck instance")
    home = Path(tempfile.mkdtemp(prefix="smoothdeck-trial-"))
    print(json.dumps(dict(build=sys.getwindowsversion().build, before=before, evidence=str(home))))
    env = dict(os.environ, SMOOTHDECK_HOME=str(home))
    app = subprocess.Popen([exe, "--try"], env=env)
    try:
        deadline = time.monotonic() + 30
        while snapshot()[1] != app.pid or not (home / "board.json").is_file():
            if app.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("Trial did not reach startup")
            time.sleep(0.2)
        for _ in range(10):
            time.sleep(0.3)
            if snapshot() != (before, app.pid) or (home / "native_shell_state.json").exists():
                raise RuntimeError("Trial altered Explorer state or exited")
        subprocess.run([exe, "--quit"], env=env, timeout=15, check=True)
        if app.wait(timeout=10) or snapshot() != (before, 0):
            raise RuntimeError("Trial exit did not preserve the shell")
        print("PASS: trial preserved native visibility and work area")
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=10)


if __name__ == "__main__":
    main()
