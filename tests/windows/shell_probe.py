"""Read-only Windows 11 Explorer probes. No changes to the desktop or user profile."""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import sys


class AppBarData(c.Structure):
    _fields_ = [
        ("size", w.DWORD), ("hwnd", w.HWND), ("callback", w.UINT), ("edge", w.UINT),
        ("rect", w.RECT), ("param", w.LPARAM),
    ]


class MonitorInfo(c.Structure):
    _fields_ = [
        ("size", w.DWORD), ("bounds", w.RECT), ("work", w.RECT),
        ("flags", w.DWORD), ("device", w.WCHAR * 32),
    ]


class ProcessEntry(c.Structure):
    _fields_ = [
        ("size", w.DWORD), ("uses", w.DWORD), ("pid", w.DWORD),
        ("heap", c.c_size_t), ("module", w.DWORD), ("threads", w.DWORD),
        ("parent", w.DWORD), ("priority", w.LONG), ("flags", w.DWORD),
        ("name", w.WCHAR * 260),
    ]


def rect(area):
    return [area.left, area.top, area.right, area.bottom]


def require_vm():
    if sys.platform != "win32" or sys.getwindowsversion().build < 22000:
        raise SystemExit("NOT RUN: interactive Windows 11 required")
    if c.sizeof(c.c_void_p) != 8:
        raise SystemExit("NOT RUN: use 64-bit Python")
    # Match the application's physical coordinates on mixed-DPI monitors.
    user = c.windll.user32
    user.SetProcessDpiAwarenessContext.argtypes = (w.HANDLE,)
    if not user.SetProcessDpiAwarenessContext(-4):
        user.GetThreadDpiAwarenessContext.restype = w.HANDLE
        user.AreDpiAwarenessContextsEqual.argtypes = (w.HANDLE, w.HANDLE)
        if not user.AreDpiAwarenessContextsEqual(user.GetThreadDpiAwarenessContext(), -4):
            raise SystemExit("NOT RUN: per-monitor v2 DPI awareness required")


def windows(name, parent=None):
    find = c.windll.user32.FindWindowExW
    find.argtypes = (w.HWND, w.HWND, w.LPCWSTR, w.LPCWSTR)
    find.restype = w.HWND
    previous = None
    while handle := find(parent, previous, name, None):
        yield handle
        previous = handle


def owner(handle):
    identify = c.windll.user32.GetWindowThreadProcessId
    identify.argtypes = (w.HWND, c.POINTER(w.DWORD))
    pid = w.DWORD()
    if not identify(handle, c.byref(pid)):
        raise RuntimeError("Window disappeared")
    return pid.value


def visible(handle):
    user = c.windll.user32
    user.IsWindowVisible.argtypes = user.IsWindow.argtypes = (w.HWND,)
    if not user.IsWindow(handle):
        raise RuntimeError("Window disappeared")
    return bool(user.IsWindowVisible(handle))


def hosts():
    return {owner(h): h for h in windows("SmoothDeckHost")}


def processes(exe: Path):
    """Count all binaries of this name, including the detached recovery watcher."""
    kernel = c.WinDLL("kernel32", use_last_error=True)
    kernel.CreateToolhelp32Snapshot.restype = w.HANDLE
    kernel.Process32FirstW.argtypes = kernel.Process32NextW.argtypes = (w.HANDLE, c.POINTER(ProcessEntry))
    kernel.CloseHandle.argtypes = (w.HANDLE,)
    listing = kernel.CreateToolhelp32Snapshot(2, 0)  # TH32CS_SNAPPROCESS
    if listing == w.HANDLE(-1).value:
        raise c.WinError(c.get_last_error())
    try:
        entry = ProcessEntry()
        entry.size = c.sizeof(entry)
        if not kernel.Process32FirstW(listing, c.byref(entry)):
            raise c.WinError(c.get_last_error())
        result = []
        while True:
            if entry.name.casefold() in {"smoothdeck.exe", exe.name.casefold()}:
                result.append(entry.pid)
            if not kernel.Process32NextW(listing, c.byref(entry)):
                if c.get_last_error() != 18:  # ERROR_NO_MORE_FILES
                    raise c.WinError(c.get_last_error())
                return sorted(result)
    finally:
        kernel.CloseHandle(listing)


def monitor_info(handle):
    query = c.windll.user32.GetMonitorInfoW
    query.argtypes = (w.HANDLE, c.POINTER(MonitorInfo))
    info = MonitorInfo()
    info.size = c.sizeof(info)
    if not query(handle, c.byref(info)):
        raise RuntimeError("Monitor disappeared")
    return info


def monitors():
    user = c.windll.user32
    result = {}
    handles = []
    callback = c.WINFUNCTYPE(w.BOOL, w.HANDLE, w.HDC, c.POINTER(w.RECT), w.LPARAM)

    @callback
    def collect(handle, dc, bounds, data):
        handles.append(handle)
        return True

    user.EnumDisplayMonitors.argtypes = (w.HDC, c.POINTER(w.RECT), callback, w.LPARAM)
    if not user.EnumDisplayMonitors(None, None, collect, 0) or not handles:
        raise RuntimeError("No monitors")
    get_dpi = c.windll.shcore.GetDpiForMonitor
    get_dpi.argtypes = (w.HANDLE, c.c_int, c.POINTER(w.UINT), c.POINTER(w.UINT))
    for handle in handles:
        info = monitor_info(handle)
        x, y = w.UINT(), w.UINT()
        if get_dpi(handle, 0, c.byref(x), c.byref(y)):
            raise RuntimeError("Cannot measure monitor DPI")
        result[info.device] = dict(bounds=rect(info.bounds), work=rect(info.work),
                                   primary=bool(info.flags & 1), dpi=[x.value, y.value])
    return result


def snapshot():
    user = c.windll.user32
    user.MonitorFromWindow.argtypes = (w.HWND, w.DWORD)
    user.MonitorFromWindow.restype = w.HANDLE
    bars = {}
    for name in ("Shell_TrayWnd", "Shell_SecondaryTrayWnd"):
        for handle in windows(name):
            device = monitor_info(user.MonitorFromWindow(handle, 2)).device
            if device in bars:
                raise RuntimeError("Ambiguous taskbar monitor")
            bars[device] = dict(kind=name, visible=visible(handle))
    icons = next((view for cls in ("Progman", "WorkerW") for root in windows(cls)
                  for desktop in windows("SHELLDLL_DefView", root)
                  for view in windows("SysListView32", desktop)), None)
    if not icons or not any(bar["kind"] == "Shell_TrayWnd" for bar in bars.values()):
        raise RuntimeError("Interactive Explorer taskbar and desktop required")
    query = c.windll.shell32.SHAppBarMessage
    query.argtypes = (w.DWORD, c.POINTER(AppBarData))
    query.restype = c.c_size_t
    appbar = AppBarData()
    appbar.size = c.sizeof(appbar)
    return dict(appbar=query(4, c.byref(appbar)), taskbars=bars, icons=visible(icons),
                monitors=monitors())
