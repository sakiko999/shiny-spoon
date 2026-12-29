"""Observe a manual Explorer restart and lock/unlock in a disposable Windows 11 VM."""
import ctypes as c
from ctypes import wintypes as w
import json

from recovery import Case, expected_journal, parse_args, wait_until
from shell_probe import hosts, owner, rect, visible, windows


class IconId(c.Structure):
    _fields_ = [("size", w.DWORD), ("host", w.HWND), ("id", w.UINT), ("guid", c.c_ubyte * 16)]


class SessionPrefix(c.Structure):
    # x64 WTSINFOEXW.Data is aligned to 8 bytes. Read only the three level-1
    # fields preceding the account, session name and logon details.
    _fields_ = [("level", w.DWORD), ("padding", w.DWORD), ("id", w.DWORD),
                ("state", c.c_int), ("flags", w.LONG)]


def locked():
    wts = c.windll.wtsapi32
    query = wts.WTSQuerySessionInformationW
    query.argtypes = (w.HANDLE, w.DWORD, c.c_int, c.POINTER(c.c_void_p), c.POINTER(w.DWORD))
    wts.WTSFreeMemory.argtypes = (c.c_void_p,)
    buffer = c.c_void_p()
    length = w.DWORD()
    if not query(None, 0xffffffff, 25, c.byref(buffer), c.byref(length)):  # WTSSessionInfoEx
        raise RuntimeError("Cannot observe the interactive session")
    try:
        if not buffer or length.value < c.sizeof(SessionPrefix):
            raise RuntimeError("Incomplete session state")
        info = SessionPrefix.from_address(buffer.value)
        if info.level != 1 or info.flags not in (0, 1):
            raise RuntimeError("Unknown session state")
        return info.flags == 0  # WTS_SESSIONSTATE_LOCK on Windows 11
    finally:
        wts.WTSFreeMemory(buffer)


def tray_rect(host):
    query = c.windll.shell32.Shell_NotifyIconGetRect
    query.argtypes = (c.POINTER(IconId), c.POINTER(w.RECT))
    key = IconId(c.sizeof(IconId), host, 1)  # TRAY_ID in tray.rs
    bounds = w.RECT()
    result = query(c.byref(key), c.byref(bounds))
    if result < 0 or bounds.right <= bounds.left or bounds.bottom <= bounds.top:
        return None
    return rect(bounds)


def explorer_pid():
    tray = next(windows("Shell_TrayWnd"), None)
    if tray:
        try:
            return owner(tray)
        except RuntimeError:
            pass
    return None


class SessionCase(Case):
    def verify_desktop(self, phase):
        def restored():
            if self.app.poll() is not None:
                raise RuntimeError("App exited during a session transition")
            try:
                active = self.ready()
                host = hosts().get(self.app.pid)
                if not active or not host:
                    return None
                if not any(owner(h) == self.app.pid and visible(h)
                           for h in windows("SmoothDeckTaskbarShow")):
                    return None
                area = tray_rect(host)
                return dict(active, tray=area) if area else None
            except RuntimeError:  # Explorer may still be constructing the shell.
                return None

        observed = wait_until(restored, 45, "Desktop, glass taskbar or tray did not return")
        saved = json.loads(self.journal.read_bytes())
        pid = explorer_pid()
        if not pid:
            raise RuntimeError("Could not identify Explorer after transition")
        self.record(phase, explorer_pid=pid, saved=saved, **observed)
        if saved != expected_journal(self.before):
            raise RuntimeError("Restart replaced the pre-takeover snapshot")

    def exercise(self):
        if locked():
            raise RuntimeError("Unlock the test session first")
        self.verify_desktop("before-restart")
        initial = explorer_pid()
        if not initial:
            raise RuntimeError("Cannot identify Explorer")
        print("Restart Windows Explorer from Task Manager in the VM within 120 seconds.", flush=True)
        wait_until(lambda: explorer_pid() not in (None, initial), 120, "No Explorer PID change")
        self.verify_desktop("after-restart")
        print("Lock the VM session with Win+L, then unlock it.", flush=True)
        wait_until(locked, 120, "No lock event")
        self.record("locked")
        wait_until(lambda: not locked(), 180, "No unlock event")
        self.verify_desktop("after-unlock")
        self.cli("--quit")


if __name__ == "__main__":
    directory, binary = parse_args(__doc__)
    SessionCase(directory, "session", binary).run()
