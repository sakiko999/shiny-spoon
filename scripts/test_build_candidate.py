"""Test GNU review settings without launching a compiler or a Windows program."""
from hashlib import sha256
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import build_candidate as candidate


def pe_header(timestamp=0):
    # DOS e_lfanew points at the PE signature followed by the COFF header.
    return (b"MZ".ljust(60, b"\0") + (64).to_bytes(4, "little")
            + b"PE\0\0\x64\x86\1\0" + timestamp.to_bytes(4, "little"))


class CandidateBuild(unittest.TestCase):
    def test_flags_are_separate_arguments_and_only_change_the_child(self):
        with tempfile.TemporaryDirectory(prefix="build spaces 试用 ") as temp:
            base = Path(temp).resolve()
            root = base / "Smooth Deck"
            cache = base / "Cargo home"
            output = base / "target"
            original = {"CARGO_HOME": str(cache), "CARGO_TARGET_DIR": "other",
                        "RUSTFLAGS": "-C debuginfo=2", "CARGO_ENCODED_RUSTFLAGS": "other",
                        "CARGO_NET_OFFLINE": "true", "PATH": "test"}
            copy = original.copy()
            child = candidate.build_env(root, output, original)
            self.assertEqual(original, copy)
            self.assertEqual(child["CARGO_TARGET_DIR"], str(output))
            self.assertEqual(child["PATH"], "test")
            self.assertEqual(child["CARGO_NET_OFFLINE"], "true")
            self.assertNotIn("RUSTFLAGS", child)
            self.assertEqual(child["CARGO_ENCODED_RUSTFLAGS"].split("\x1f"), [
                f"--remap-path-prefix={cache}=/cargo", f"--remap-path-prefix={root}=/src",
                "-C", "link-arg=-Wl,--no-insert-timestamp",
            ])

    def test_hash_verification_still_requires_the_program_resources(self):
        with tempfile.TemporaryDirectory() as temp:
            exe = Path(temp) / "smoothdeck.exe"
            content = pe_header() + b"synthetic bytes"
            exe.write_bytes(content)
            expected = sha256(content).hexdigest()
            with patch.object(candidate.check_release, "main") as resources:
                self.assertEqual(candidate.verify(exe, expected.upper()), expected)
                resources.assert_called_once_with(exe)
                self.assertEqual(candidate.verify(exe, None), expected)
                exe.write_bytes(content + b"changed")
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    candidate.verify(exe, expected)
                resources.side_effect = ValueError("missing resource")
                with self.assertRaisesRegex(ValueError, "missing resource"):
                    candidate.verify(exe, None)

    def test_timestamp_must_be_zero_even_when_the_digest_matches(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(candidate.check_release, "main"):
            exe = Path(temp) / "smoothdeck.exe"
            for data in [pe_header(1), pe_header(0xffffffff), b"", pe_header()[:-1],
                         pe_header().replace(b"PE", b"XX"), pe_header().replace(b"MZ", b"XX")]:
                with self.subTest(data=data):
                    exe.write_bytes(data)
                    with self.assertRaisesRegex(ValueError, "PE"):
                        candidate.verify(exe, sha256(data).hexdigest())

    def test_only_the_locked_cross_target_is_built_without_starting_it(self):
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {"CARGO_NET_OFFLINE": "true"}):
            dest = Path(temp).resolve()
            with patch.object(candidate.subprocess, "run") as run, patch.object(candidate, "verify") as verify:
                candidate.build(dest, "a" * 64)
                run.assert_called_once()
                args, kwargs = run.call_args
                self.assertEqual(args[0], ["cargo", "build", "--release", "--locked", "--target",
                                           "x86_64-pc-windows-gnu", "-p", "deck-win"])
                self.assertTrue(kwargs["check"])
                self.assertEqual(kwargs["env"]["CARGO_TARGET_DIR"], str(dest))
                verify.assert_called_once_with(dest / "x86_64-pc-windows-gnu/release/smoothdeck.exe", "a"*64)
