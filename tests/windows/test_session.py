import ctypes as c
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

from recovery import expected_journal
from session import IconId, SessionCase, SessionPrefix
from test_recovery import fixture


class SessionChecks(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "win32" and c.sizeof(c.c_void_p) == 8, "Windows x64 ABI")
    def test_session_and_icon_struct_offsets(self):
        self.assertEqual(c.sizeof(IconId), 40)
        self.assertEqual(IconId.guid.offset, 20)
        self.assertEqual(SessionPrefix.flags.offset, 16)

    def test_replaced_original_journal_is_rejected(self):
        case = SessionCase.__new__(SessionCase)
        case.before = fixture()
        case.app = Mock(pid=9)
        case.app.poll.return_value = None
        journal = expected_journal(case.before)
        case.journal = Mock(spec=Path)
        case.record = Mock()
        case.ready = Mock(return_value={"journal": True})
        with (patch("session.hosts", return_value={9: 43}),
              patch("session.windows", return_value=iter([64, 65])),
              patch("session.owner", return_value=9),
              patch("session.visible", return_value=True),
              patch("session.tray_rect", return_value=[0, 0, 16, 16]),
              patch("session.explorer_pid", return_value=32)):
            case.journal.read_bytes.return_value = json.dumps(journal).encode()
            case.verify_desktop("initial")
            journal["desktop_icons_were_visible"] = True
            case.journal.read_bytes.return_value = json.dumps(journal).encode()
            with self.assertRaisesRegex(RuntimeError, "pre-takeover snapshot"):
                case.verify_desktop("restart")

    def test_lock_and_restart_are_both_observed_before_quit(self):
        case = SessionCase.__new__(SessionCase)
        case.record = Mock()
        case.verify_desktop = Mock()
        case.cli = Mock()
        with (patch("session.locked", side_effect=[False, False, True, True, False]),
              patch("session.explorer_pid", side_effect=[23, 23, None, 51]),
              patch("recovery.time.sleep"), patch("builtins.print")):
            case.exercise()
        phases = [call.args[0] for call in case.verify_desktop.call_args_list]
        self.assertEqual(phases, ["before-restart", "after-restart", "after-unlock"])
        case.record.assert_called_once_with("locked")
        case.cli.assert_called_once_with("--quit")
