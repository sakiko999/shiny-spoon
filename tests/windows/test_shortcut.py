import unittest
from unittest.mock import Mock, patch

from shortcut import ConflictCase, test_shortcut as hold_shortcut


class ShortcutChecks(unittest.TestCase):
    def test_release_only_owned_key_even_if_test_fails(self):
        user = Mock()
        user.RegisterHotKey.side_effect = [1, 0]
        with (
            patch("shortcut.c.WinDLL", create=True, return_value=user),
            patch("shortcut.c.get_last_error", create=True, return_value=1409),
        ):
            with self.assertRaisesRegex(ValueError, "simulated failure"):
                with hold_shortcut() as acquired:
                    self.assertTrue(acquired)
                    raise ValueError("simulated failure")
            with hold_shortcut() as acquired:
                self.assertFalse(acquired)
        user.UnregisterHotKey.assert_called_once()

    def test_missing_conflict_prompt_is_a_failure(self):
        case = ConflictCase.__new__(ConflictCase)
        with self.assertRaisesRegex(RuntimeError, "Missing warning"):
            case.exercise()
