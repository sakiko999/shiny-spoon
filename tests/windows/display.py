"""Observe a manual mixed-DPI primary display disconnect and reconnect in trial mode."""
import ctypes as c
from ctypes import wintypes as w

from recovery import Case, parse_args, wait_until
from shell_probe import owner, rect, snapshot, visible, windows


def primary(shell):
    matches = [m for m in shell["monitors"].values() if m["primary"]]
    return matches[0] if len(matches) == 1 else None


def geometry(pid):
    user = c.windll.user32
    user.GetWindowRect.argtypes = (w.HWND, c.POINTER(w.RECT))
    user.GetDpiForWindow.argtypes = (w.HWND,)
    result = {}
    for kind in ("Desktop", "TaskbarShow", "TaskbarInput"):
        owned = [h for h in windows("SmoothDeck" + kind) if owner(h) == pid and visible(h)]
        bounds = w.RECT()
        if len(owned) != 1 or not user.GetWindowRect(owned[0], c.byref(bounds)):
            return None
        result[kind] = dict(bounds=rect(bounds), dpi=user.GetDpiForWindow(owned[0]))
    return result


def aligned(screen, positions):
    if not screen or not positions:
        return False
    if any(item["dpi"] != screen["dpi"][0] for item in positions.values()):
        return False
    left, top, right, bottom = screen["bounds"]
    bottom = min(bottom, screen["work"][3])
    x1, y1, x2, y2 = positions["TaskbarInput"]["bounds"]
    return (positions["Desktop"]["bounds"] == screen["bounds"]
            and positions["TaskbarShow"]["bounds"] == [left, top, right, bottom]
            and left <= x1 < x2 <= right and top <= y1 < y2 <= bottom
            and x2 - x1 > 1 and y2 - y1 > 1)


class DisplayCase(Case):
    # Display-only runs must never require or enable shell takeover.
    trial = True

    def observe_layout(self, phase, changed):
        def settled():
            if self.app.poll() is not None or self.journal.exists():
                raise RuntimeError("Trial exited or created a shell journal")
            try:
                shell = snapshot()
                screen = primary(shell)
                if not screen:
                    return None
                if changed:
                    if (len(shell["monitors"]) >= len(self.before["monitors"])
                            or screen["dpi"] == primary(self.before)["dpi"]):
                        return None
                elif shell != self.before:
                    return None
                positions = geometry(self.app.pid)
                if aligned(screen, positions):
                    return dict(shell=shell, windows=positions)
            except RuntimeError:
                pass  # A monitor or shell window can vanish mid-sample.
            return None

        metrics = wait_until(settled, 150, f"Layout failed to settle during {phase}")
        self.record(phase, **metrics)

    def exercise(self):
        self.observe_layout("initial", False)
        print("Disconnect the primary display. The new primary must have a different scale.", flush=True)
        self.observe_layout("disconnected", True)
        print("Reconnect and restore the original display order, DPI and primary.", flush=True)
        self.observe_layout("reconnected", False)
        self.cli("--quit")


if __name__ == "__main__":
    directory, binary = parse_args(__doc__, trial_only=True)
    case = DisplayCase(directory, "display", binary)
    if len({m["dpi"][0] for m in case.before["monitors"].values()}) < 2:
        raise SystemExit("NOT RUN: two active displays with different DPI required")
    case.run()
