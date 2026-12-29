from copy import deepcopy
import unittest

from display import aligned, primary
from test_recovery import fixture


class DisplayChecks(unittest.TestCase):
    def test_mixed_scale_disconnect_requires_remeasured_windows(self):
        shell = fixture()
        current = primary(shell)
        positions = {
            "Desktop": dict(bounds=[0, 0, 1920, 1080], dpi=96),
            "TaskbarShow": dict(bounds=[0, 0, 1920, 1032], dpi=96),
            "TaskbarInput": dict(bounds=[10, 900, 1800, 1020], dpi=96),
        }
        self.assertTrue(aligned(current, positions))
        for key in positions:
            stale = deepcopy(positions)
            stale[key]["dpi"] = 144
            self.assertFalse(aligned(current, stale))
        del shell["monitors"]["main"]
        self.assertIsNone(primary(shell))
        shell["monitors"]["left"]["primary"] = True
        next_screen = primary(shell)
        self.assertFalse(aligned(next_screen, positions))
        fresh = {
            "Desktop": dict(bounds=[-2560, -200, 0, 1240], dpi=144),
            "TaskbarShow": dict(bounds=[-2560, -200, 0, 1168], dpi=144),
            "TaskbarInput": dict(bounds=[-2000, 991, -20, 1168], dpi=144),
        }
        self.assertTrue(aligned(next_screen, fresh))
        for stale_bounds in ([-2000, 991, -20, 1169], [-500, 10, -499, 11],
                             [-2700, 991, -20, 1168], [1, 0, 1200, 300]):
            fresh["TaskbarInput"]["bounds"] = stale_bounds
            self.assertFalse(aligned(next_screen, fresh))
