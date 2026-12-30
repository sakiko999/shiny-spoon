"""Exercise two owned test windows in an interactive disposable VM. Never select an app by its name alone."""
import argparse
import ctypes as c
from ctypes import wintypes as w
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time

from review_session import review_id


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def fingerprint(exe):
    with exe.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def current_runtime():
    if os.name != "nt" or c.sizeof(c.c_void_p) != 8:
        return "unsupported"
    if hasattr(c.windll.ntdll, "wine_get_version"):
        return "wine"
    version = sys.getwindowsversion()
    return "windows11" if version.build >= 22000 and version.product_type == 1 else "other-windows"


class Position(c.Structure):
    _fields_ = [("hwnd", w.HWND), ("after", w.HWND), ("x", c.c_int), ("y", c.c_int),
                ("cx", c.c_int), ("cy", c.c_int), ("flags", w.UINT)]


class WindowClass(c.Structure):
    _fields_ = [("style", w.UINT), ("procedure", c.c_void_p),
                ("class_extra", c.c_int), ("window_extra", c.c_int),
                ("instance", w.HINSTANCE), ("icon", w.HICON), ("cursor", w.HANDLE),
                ("brush", w.HBRUSH), ("menu", w.LPCWSTR), ("name", w.LPCWSTR)]


class Pair:
    """Private window procedure with an optional minimum-size constraint for rollback testing."""

    def __init__(self, work):
        self.user = u = c.WinDLL("user32", use_last_error=True)
        self.kernel = c.WinDLL("kernel32", use_last_error=True)
        self.kernel.GetModuleHandleW.restype = w.HMODULE
        self.handles = []
        self.stop = threading.Event()
        self.ready = queue.Queue()
        self.constrain = False
        self.work = work
        self.thread = threading.Thread(target=self.pump, daemon=True)
        u.SetProcessDpiAwarenessContext.argtypes = [w.HANDLE]
        u.SetProcessDpiAwarenessContext(w.HANDLE(-4))
        u.RegisterClassW.argtypes = [c.POINTER(WindowClass)]
        u.UnregisterClassW.argtypes = [w.LPCWSTR, w.HINSTANCE]
        u.CreateWindowExW.argtypes = [
            w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, c.c_int, c.c_int, c.c_int, c.c_int,
            w.HWND, w.HMENU, w.HINSTANCE, w.LPVOID,
        ]
        u.CreateWindowExW.restype = w.HWND
        u.GetWindowRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
        u.DestroyWindow.argtypes = [w.HWND]
        u.SetWindowPos.argtypes = [w.HWND, w.HWND, c.c_int, c.c_int, c.c_int, c.c_int, w.UINT]
        u.DefWindowProcW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
        u.DefWindowProcW.restype = c.c_ssize_t

    def pump(self):
        u = self.user
        name = "SmoothDeckFixture-" + str(os.getpid())
        instance = self.kernel.GetModuleHandleW(None)
        ready = False

        @c.WINFUNCTYPE(c.c_ssize_t, w.HWND, w.UINT, w.WPARAM, w.LPARAM)
        def procedure(hwnd, msg, wp, lp):
            if msg == 0x46 and self.constrain and len(self.handles) == 2 and hwnd == self.handles[1]:
                position = Position.from_address(lp)
                if not position.flags & 1 and position.cx > 240:
                    position.cx -= 24
                    self.constrain = False
            return u.DefWindowProcW(hwnd, msg, wp, lp)

        definition = WindowClass(procedure=c.cast(procedure, c.c_void_p), instance=instance, name=name)
        try:
            require(u.RegisterClassW(c.byref(definition)), "cannot register test window")
            left, top, right, bottom = self.work
            width = max(320, (right - left) // 3)
            height = max(220, (bottom - top) // 3)
            for index in range(2):
                hwnd = u.CreateWindowExW(
                    0x40000, name, f"SmoothDeck workspace fixture {index}", 0x10CF0000,
                    left + 41 + index * 103, top + 52 + index * 91,
                    width, height, None, None, instance, None,
                )
                require(hwnd, "cannot create test window")
                self.handles.append(hwnd)
            ready = True
            self.ready.put(None)
            msg = w.MSG()
            while not self.stop.is_set():
                while u.PeekMessageW(c.byref(msg), None, 0, 0, 1):
                    u.TranslateMessage(c.byref(msg))
                    u.DispatchMessageW(c.byref(msg))
                self.stop.wait(0.005)
        except Exception as exc:
            if not ready:
                self.ready.put(exc)
            else:
                raise
        finally:
            for hwnd in self.handles:
                u.DestroyWindow(hwnd)
            u.UnregisterClassW(name, instance)

    def rects(self):
        result = []
        for hwnd in self.handles:
            r = w.RECT()
            require(self.user.GetWindowRect(hwnd, c.byref(r)), "test window lost")
            result.append([r.left, r.top, r.right, r.bottom])
        return result

    def offset_first(self):
        x, y, right, bottom = self.rects()[0]
        require(self.user.SetWindowPos(self.handles[0], None, x + 29, y + 17, right - x, bottom - y - 20,
                                       0x214), "test move failed")

    def __enter__(self):
        self.thread.start()
        error = self.ready.get(timeout=10)
        if error:
            raise error
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join(timeout=5)
        require(not self.thread.is_alive(), "fixture thread did not exit")


def select_owned(windows, before, process):
    selected = []
    for bounds in before:
        matches = [item for item in windows if item["process"].lower() == process.lower()
                   and item["bounds"] == bounds and item["state"] == "normal"]
        require(len(matches) == 1, "cannot identify an unambiguous test window")
        selected.append(matches[0])
    require(len({item["id"] for item in selected}) == 2, "duplicate test window")
    return selected


def exercise(exe, folder, unplug=False):
    env = dict(os.environ, SMOOTHDECK_HOME=str(folder / "profile"), LOCALAPPDATA=str(folder / "unused"))

    def run(command, *args, expected=0):
        result = subprocess.run([exe, "--workspace-" + command, *args], env=env,
                                capture_output=True, timeout=50)
        require(result.returncode == expected, f"{command} returned {result.returncode}")
        return json.loads(result.stdout)

    first = run("inventory")
    primary = next(d for d in first["displays"] if d["primary"])
    left, top, right, bottom = primary["work"]
    require(right - left >= 960 and bottom - top >= 560, "need a larger primary work area")
    with Pair(primary["work"]) as pair:
        initial = pair.rects()
        inventory = run("inventory")
        owned = select_owned(inventory["windows"], initial, Path(sys.executable).name)
        inventory["windows"] = owned
        inventory_path = folder / "inventory.json"
        inventory_path.write_text(json.dumps(inventory), encoding="utf8")
        target = folder / "work.json"
        spec = dict(version=1, name="Two test windows", placements=[
            dict(process=w["process"], window=w["id"], display="primary", frame=frame)
            for w, frame in zip(owned, [[0, 0, 5000, 10000], [5000, 0, 10000, 10000]])
        ])
        stale = dict(spec, placements=[dict(spec["placements"][0], window="window-0000000000000000")])
        require(all(w["id"] != stale["placements"][0]["window"] for w in inventory["windows"]), "unexpected fixture key")
        target.write_text(json.dumps(stale), encoding="utf8")
        missing = run("preview", target)
        require(missing["items"][0]["outcome"] == "missing" and pair.rects() == initial, "stale target matched")
        target.write_text(json.dumps(spec), encoding="utf8")
        offline = run("plan", target, inventory_path)
        preview = run("preview", target)
        require(preview == offline and initial == pair.rects(), "preview drift or mutation")
        require(all(step["outcome"] == "planned" for step in preview["items"]), "unexpected preview")
        require(not (folder / "profile").exists(), "preview created workspace state")
        applied = run("apply", target)
        positioned = pair.rects()
        require(positioned == [step["target"] for step in offline["items"]], "window sizes differ from plan")
        require(positioned == [step["observed"] for step in applied["items"]], "readback drift")
        journal = folder / "profile" / "workspace-state.json"
        require(journal.is_file(), "missing recovery journal")
        restored = run("restore")
        actual_restore = pair.rects()
        require(initial == actual_restore and not journal.exists(), "restore incomplete")

        run("apply", target)
        pair.offset_first()
        manual = pair.rects()
        manual_undo = run("restore")
        manual_after = pair.rects()
        require(manual_after == [manual[0], initial[1]], "restore overwrote a manual move")
        require(manual_undo["items"][-1]["outcome"] == "changed", "manual move not detected")

        pair.constrain = True
        denied = run("apply", target, expected=1)
        after_denial = pair.rects()
        require(after_denial == manual_after and not journal.exists(), "partial movement not rolled back")
        require(denied["pending"] == 0 and not denied["success"], "failure misreported")

        report = dict(inventory=inventory, workspace=spec, offline=offline, preview=preview, stale=missing,
                      applied=applied, observed=positioned, restored=restored, after_restore=actual_restore,
                      manual=manual, manual_undo=manual_undo, after_manual=manual_after,
                      partial=denied, after_partial=after_denial)
        if unplug:
            require(len(inventory["displays"]) == 2, "start with exactly two monitors")
            external = next(m for m in inventory["displays"] if not m["primary"])
            require(external["id"].startswith("display-"), "no stable external display identity")
            second = dict(version=1, name="Monitor fallback",
                          placements=[dict(spec["placements"][1], display=external["id"])])
            target.write_text(json.dumps(second), encoding="utf8")
            available = run("preview", target)
            require(not available["items"][0]["fallback"], "external display not selected")
            placed = run("apply", target)
            visible = pair.rects()[1]
            require(visible == available["items"][0]["target"], "not positioned on external screen")
            input("Disconnect the secondary monitor in this disposable VM, then press Enter. ")
            time.sleep(2)
            reduced = run("inventory")
            require(len(reduced["displays"]) == 1, "secondary display still present")
            rescued = run("restore")
            accessible = pair.rects()
            work = reduced["displays"][0]["work"]
            require(all(rect[0] < work[2] and rect[2] > work[0] and rect[1] < work[3] and rect[3] > work[1]
                        for rect in accessible), "window lost after disconnect")
            fallback = run("preview", target)
            require(fallback["items"][0]["fallback"], "no primary fallback")
            moved = run("apply", target)
            after = pair.rects()[1]
            require(after == fallback["items"][0]["target"], "offscreen after fallback")
            undo = run("restore")
            report["unplug"] = dict(available=available, placed=placed, on_secondary=visible,
                                    rescued=rescued, accessible=accessible, displays=reduced["displays"],
                                    fallback=fallback, applied=moved, observed=after, restored=undo)
        return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--synthetic-windows", action="store_true", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--simulation", action="store_true")
    parser.add_argument("--unplug", action="store_true")
    args = parser.parse_args()
    runtime = current_runtime()
    if runtime == "unsupported" or (runtime != "windows11" and not args.simulation):
        parser.error("Requires Windows 11 x64. Simulations are never native release evidence.")
    if args.output.exists() or args.output.is_symlink():
        parser.error("Choose a new output file")
    exe = args.exe.resolve(strict=True)
    start = datetime.now(timezone.utc).isoformat()
    summary = dict(version=1, runtime=runtime, simulation=args.simulation, reviewId=review_id(),
                   os_build=sys.getwindowsversion().build, started=start, sha256=fingerprint(exe))
    with tempfile.TemporaryDirectory(prefix="smoothdeck-workspace-") as temp:
        summary["test"] = exercise(exe, Path(temp), args.unplug)
    require(summary["sha256"] == fingerprint(exe), "binary changed during exercise")
    summary["finished"] = datetime.now(timezone.utc).isoformat()
    with args.output.open("x", encoding="utf8") as stream:
        json.dump(summary, stream, indent=2, ensure_ascii=False)
    print("Workspace preview, live movement, restore, manual adjustment and partial failure passed",
          f"({runtime}, simulation={args.simulation})")


if __name__ == "__main__":
    main()
