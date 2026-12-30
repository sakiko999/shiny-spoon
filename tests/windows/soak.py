"""Explicit 24-hour Windows 11 VM takeover exercise. Never started by normal builds."""
import argparse
from contextlib import ExitStack
import ctypes as c
from ctypes import wintypes as w
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
import time
from uuid import uuid4

from recovery import Case, fingerprint
from shell_probe import hosts, owner, processes, require_vm, visible, windows
from soak_evidence import COUNT, INTERVAL_MS, review_soak
from workspace import current_runtime


class Memory(c.Structure):
    _fields_ = [("size", w.DWORD), ("faults", w.DWORD)] + [
        (key, c.c_size_t) for key in ("peak", "working", "peakPaged", "paged", "peakNonPaged",
                                     "nonPaged", "pagefile", "peakPagefile", "private")]


def bind(module, name, result, *args):
    fn = getattr(module, name)
    fn.argtypes, fn.restype = args, result
    return fn


def checked(value):
    if not value:
        raise c.WinError(c.get_last_error())
    return value


def machine_tag(token):
    # Salted per run. No raw MachineGuid, host name or user path in the log.
    import winreg
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Cryptography",
                        access=winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as key:
        value = winreg.QueryValueEx(key, "MachineGuid")[0]
    if not isinstance(value, str) or not value.strip():
        raise RuntimeError("Windows machine identity unavailable")
    return sha256((token + "/" + value).encode("utf8")).hexdigest()


class ProcessProbe:
    def __init__(self, stack, pid, exe):
        kernel = c.WinDLL("kernel32", use_last_error=True)
        user = c.WinDLL("user32", use_last_error=True)
        psapi = c.WinDLL("psapi", use_last_error=True)
        open_process = bind(kernel, "OpenProcess", w.HANDLE, w.DWORD, w.BOOL, w.DWORD)
        close = bind(kernel, "CloseHandle", w.BOOL, w.HANDLE)
        self.handle = checked(open_process(0x100000 | 0x400 | 0x10, 0, pid))
        stack.callback(close, self.handle)
        query = bind(kernel, "QueryFullProcessImageNameW", w.BOOL, w.HANDLE, w.DWORD, w.LPWSTR,
                     c.POINTER(w.DWORD))
        buffer = c.create_unicode_buffer(32768)
        size = w.DWORD(len(buffer))
        checked(query(self.handle, 0, buffer, c.byref(size)))
        if not Path(buffer.value).samefile(exe):
            raise RuntimeError("Unexpected process image")
        self.wait = bind(kernel, "WaitForSingleObject", w.DWORD, w.HANDLE, w.DWORD)
        self.get_times = bind(kernel, "GetProcessTimes", w.BOOL, w.HANDLE, *([c.POINTER(c.c_uint64)]*4))
        self.memory = bind(psapi, "GetProcessMemoryInfo", w.BOOL, w.HANDLE, c.POINTER(Memory), w.DWORD)
        self.handles = bind(kernel, "GetProcessHandleCount", w.BOOL, w.HANDLE, c.POINTER(w.DWORD))
        self.gui = bind(user, "GetGuiResources", w.DWORD, w.HANDLE, w.DWORD)
        self.uptime = bind(kernel, "GetTickCount64", c.c_uint64)
        self.unbiased = bind(kernel, "QueryUnbiasedInterruptTime", w.BOOL, c.POINTER(c.c_uint64))

    def times(self):
        if self.wait(self.handle, 0) != 258:  # WAIT_TIMEOUT
            raise RuntimeError("Test process or recovery watcher exited")
        values = [c.c_uint64() for _ in range(4)]
        checked(self.get_times(self.handle, *(c.byref(item) for item in values)))
        born, _, kernel, user = (item.value for item in values)
        return born // 10_000 - 11_644_473_600_000, kernel + user

    def clocks(self):
        awake = c.c_uint64()
        checked(self.unbiased(c.byref(awake)))
        return dict(monotonic=self.uptime(), wall=time.time_ns() // 1_000_000, awake=awake.value // 10_000)

    def counters(self):
        memory = Memory()
        memory.size = c.sizeof(memory)
        checked(self.memory(self.handle, c.byref(memory), memory.size))
        count = w.DWORD()
        checked(self.handles(self.handle, c.byref(count)))
        def objects(category):
            c.set_last_error(0)
            number = self.gui(self.handle, category)
            if not number and c.get_last_error():
                raise c.WinError(c.get_last_error())
            return number

        return dict(privateBytes=memory.private, workingSet=memory.working,
                    handles=count.value, gdi=objects(0), user=objects(1))


def elapsed_us(start):
    return max(1, (time.perf_counter_ns() - start) // 1000)


class DesktopProbe:
    def __init__(self, pid):
        self.pid = pid
        user = c.WinDLL("user32", use_last_error=True)
        self.message = checked(bind(user, "RegisterWindowMessageW", w.UINT, w.LPCWSTR)(
            "SmoothDeckToggleInstance"))
        self.send = bind(user, "SendMessageTimeoutW", c.c_ssize_t, w.HWND, w.UINT, w.WPARAM, w.LPARAM,
                         w.UINT, w.UINT, c.POINTER(c.c_size_t))
        self.style = bind(user, "GetWindowLongW", w.LONG, w.HWND, c.c_int)
        self.post = bind(user, "PostMessageW", w.BOOL, w.HWND, w.UINT, w.WPARAM, w.LPARAM)
        self.host = hosts()[pid]
        self.desktop, = [h for h in windows("SmoothDeckDesktop") if owner(h) == pid and visible(h)]

    def assert_owners(self):
        if owner(self.host) != self.pid or owner(self.desktop) != self.pid:
            raise RuntimeError("Desk or host changed owner")

    def response(self):
        self.assert_owners()
        result = c.c_size_t()
        start = time.perf_counter_ns()
        checked(self.send(self.host, 0, 0, 0, 2, 2000, c.byref(result)))
        return elapsed_us(start)

    def overlay(self):
        self.assert_owners()
        c.set_last_error(0)
        style = self.style(self.desktop, -20)
        if not style and c.get_last_error():
            raise c.WinError(c.get_last_error())
        return bool(style & 8)  # WS_EX_TOPMOST

    def toggle(self, expected):
        if self.overlay() == expected:
            raise RuntimeError("Unexpected initial overlay state")
        start = time.perf_counter_ns()
        checked(self.post(self.host, self.message, 1, 0))
        while elapsed_us(start) < 3_000_000:
            if self.overlay() == expected:
                return elapsed_us(start)
            time.sleep(0.002)
        raise RuntimeError("Desk toggle timed out")


def write_row(output, **row):
    line = json.dumps(row, separators=(",", ":"), allow_nan=False)
    output.write((line + "\n").encode("utf8"))
    output.flush()
    os.fsync(output.fileno())


class SoakCase(Case):
    def __init__(self, directory, exe, smoke):
        self.token = uuid4().hex
        self.smoke = smoke
        self.output = directory / "samples.jsonl"
        super().__init__(directory, "quit", exe)

    def record(self, phase, **values):
        if phase == "before":
            values["run"] = self.token
        super().record(phase, **values)

    def identity(self, app, watchdog, watcher):
        return dict(run=self.token, host=machine_tag(self.token), pid=self.app.pid,
                    created=app.times()[0], watcher=watcher, watcherCreated=watchdog.times()[0])

    def exercise(self):
        count, interval = (7, 5000) if self.smoke else (COUNT, INTERVAL_MS)
        self.count = count
        active = self.ready()
        if not active:
            raise RuntimeError("Lost test process")
        watcher, = [pid for pid in active["processes"] if pid != self.app.pid]
        with ExitStack() as stack:
            app = ProcessProbe(stack, self.app.pid, self.exe)
            watchdog = ProcessProbe(stack, watcher, self.exe)
            desktop = DesktopProbe(self.app.pid)
            out = stack.enter_context(self.output.open("xb"))
            identity = self.identity(app, watchdog, watcher)
            write_row(out, kind="start", schema=1, platform=current_runtime(), architecture=64,
                      protocol="smoke" if self.smoke else "takeover-24h", sha256=self.digest,
                      build=sys.getwindowsversion().build, cpus=os.cpu_count(), **identity)
            for index in range(count):
                if index:
                    deadline = origin + index * interval
                    while (remaining := deadline - app.uptime()) > 0:
                        time.sleep(min(remaining / 1000, 1.0))
                        if self.app.poll() is not None:
                            raise RuntimeError("App stopped during sampling")
                stamps = app.clocks()
                if not index:
                    origin = stamps["monotonic"]
                if abs(stamps["monotonic"] - origin - index*interval) > 10000:
                    raise RuntimeError("Missed a sampling interval")
                if self.identity(app, watchdog, watcher) != identity:
                    raise RuntimeError("Process or Windows host changed")
                current = self.ready()
                if not current or current["processes"] != active["processes"]:
                    raise RuntimeError("Lost Explorer takeover or recovery watcher")
                response = desktop.response()
                toggles = [desktop.toggle(True), desktop.toggle(False)] if index % 5 == 0 else []
                write_row(out, kind="sample", index=index, cpu100ns=app.times()[1], responseUs=response,
                          toggleUs=toggles, desktop=current, **identity, **stamps, **app.counters())
                if index % 60 == 0 or index == count-1:
                    print(f"Saved {index+1}/{count} samples", flush=True)
        self.cli("--quit")

    def collect(self):
        self.run()
        with self.output.open("ab") as output:
            write_row(output, kind="end", run=self.token, count=self.count, sha256=self.digest,
                      observations=fingerprint(self.home / "observations.jsonl"))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disposable-vm", action="store_true", required=True)
    parser.add_argument("--exercise-takeover", action="store_true", required=True)
    parser.add_argument("--smoke", action="store_true", help="30-second rehearsal, cannot pass release checks")
    parser.add_argument("exe", type=Path)
    parser.add_argument("directory", type=Path, help="new output directory, usually EVIDENCE/soak")
    args = parser.parse_args(argv)
    if current_runtime() != "windows11":
        parser.error("requires native x64 Windows 11 in an interactive disposable VM")
    require_vm()
    exe = args.exe.resolve(strict=True)
    if (not exe.is_file() or exe.name.lower() != "smoothdeck.exe" or hosts() or processes(exe)
            or not list(windows("Shell_TrayWnd"))):
        parser.error("use smoothdeck.exe and a clean, interactive Explorer desktop")
    args.directory.mkdir(parents=True, exist_ok=False)
    SoakCase(args.directory, exe, args.smoke).collect()
    if args.smoke:
        print("Rehearsal only. No 24-hour result.")
        return 0
    result = review_soak(exe, args.directory)
    print(json.dumps(result, allow_nan=False, indent=2))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
