"""Verify independent emergency exit and a pre-existing hotkey owner in a disposable VM."""
from contextlib import contextmanager
import ctypes as c
from ctypes import wintypes as w

from recovery import Case, parse_args, wait_until
from shell_probe import owner, snapshot, windows


@contextmanager
def test_shortcut():
    """Hold the shortcut for this test thread and always release our own registration."""
    user = c.WinDLL("user32", use_last_error=True)
    user.RegisterHotKey.argtypes = (w.HWND, c.c_int, w.UINT, w.UINT)
    user.UnregisterHotKey.argtypes = (w.HWND, c.c_int)
    key_id = 0x514
    acquired = bool(user.RegisterHotKey(None, key_id, 7, ord("Q")))  # Ctrl + Alt + Shift
    if not acquired and c.get_last_error() != 1409:  # ERROR_HOTKEY_ALREADY_REGISTERED
        raise c.WinError(c.get_last_error())
    try:
        yield acquired
    finally:
        if acquired and not user.UnregisterHotKey(None, key_id):
            raise RuntimeError("Lost the test thread's shortcut registration")


def assert_shortcut_free():
    with test_shortcut() as acquired:
        if not acquired:
            raise RuntimeError("Ctrl+Alt+Shift+Q is still registered")


def warning_present(pid):
    # Restrict the read to a standard message box belonging to this app.
    message = c.windll.user32.SendMessageTimeoutW
    message.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM, w.UINT, w.UINT, c.POINTER(c.c_size_t))
    message.restype = w.LPARAM
    for dialog in windows("#32770"):
        if owner(dialog) != pid:
            continue
        for label in windows("Static", dialog):
            text = c.create_unicode_buffer(2048)
            copied = c.c_size_t()
            if message(label, 13, len(text), c.addressof(text), 2, 500, c.byref(copied)):  # WM_GETTEXT
                if "--quit" in text.value and "--restore" in text.value:
                    return True
    return False


class ShortcutCase(Case):
    def exercise(self):
        with test_shortcut() as acquired:
            if acquired:
                raise RuntimeError("App did not register the recovery shortcut")
        self.record("shortcut-claimed")
        print("Press Ctrl+Alt+Shift+Q within 60 seconds. Do not use the tray.", flush=True)
        wait_until(lambda: self.app.poll() is not None, 60, "Shortcut did not exit the app")
        assert_shortcut_free()
        self.record("shortcut-released")


class ConflictCase(Case):
    warned = False

    def ready(self):
        if not self.warned and warning_present(self.app.pid):
            shell = snapshot()
            if shell != self.before or self.journal.exists():
                raise RuntimeError("Warning must appear before takeover")
            self.warned = True
            self.record("warning-before-takeover", shell=shell, journal=False)
            print("Warning verified. Dismiss it now.", flush=True)
        return super().ready()

    def exercise(self):
        if not self.warned:
            raise RuntimeError("Missing warning with --quit and --restore")
        self.cli("--quit")


def main():
    root, exe = parse_args(__doc__)
    assert_shortcut_free()
    ShortcutCase(root, "shortcut", exe).run()
    with test_shortcut() as acquired:
        if not acquired:
            raise RuntimeError("Cannot establish controlled conflict")
        print("Wait for the terminal to confirm the warning before dismissing it.", flush=True)
        case = ConflictCase(root, "conflict", exe)
        case.run()
    assert_shortcut_free()
    case.record("owner-released")


if __name__ == "__main__":
    main()
