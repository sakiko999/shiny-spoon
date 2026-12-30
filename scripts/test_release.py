import struct
import unittest
from pathlib import Path

from check_release import check_manifest, check_version, unpack_res


def record(kind, payload):
    header = struct.pack("<IIHHHH16x", len(payload), 32, 0xffff, kind, 0xffff, 1)
    return header + payload + bytes(-len(payload) % 4)


def block(key, value=b"", children=b"", text=False):
    opening = struct.pack("<HHH", 0, len(value) // (2 if text else 1), text)
    opening += (key + "\0").encode("utf-16-le")
    body = opening + bytes(-len(opening) % 4) + value + children
    return struct.pack("<H", len(body)) + body[2:] + bytes(-len(body) % 4)


def version_fixture(version="1.2.3", flags=0, mask=0x3f):
    fixed = struct.pack("<8I20x", 0xFEEF04BD, 0x10000, 0x10002, 0x30000, 0x10002, 0x30000, mask, flags)
    fields = {"FileVersion": version, "ProductVersion": version,
              "OriginalFilename": "smoothdeck.exe", "ProductName": "SmoothDeck"}
    strings = b"".join(block(key, (value + "\0").encode("utf-16-le"), text=True)
                       for key, value in fields.items())
    info = block("StringFileInfo", children=block("000004b0", children=strings, text=True), text=True)
    return block("VS_VERSION_INFO", fixed, info)


class ReleaseTests(unittest.TestCase):
    def test_cross_compiler_resource_alignment(self):
        data = record(0, b"") + record(16, b"abc") + record(24, b"xy")
        self.assertEqual(unpack_res(data), {16: b"abc", 24: b"xy"})
        for bad in (data[:8], data[:-3], bytes(32), record(24, b"x"), data + record(16, b"x")):
            with self.subTest(size=len(bad)), self.assertRaises(ValueError):
                unpack_res(bad)

    def test_manifest_settings_require_windows_namespaces(self):
        xml = Path("crates/deck-win/res/smoothdeck.manifest").read_bytes()
        check_manifest(xml)
        for old, new in ((b"PerMonitorV2", b"System"), (b"true", b"false"),
                         (b"asInvoker", b"highestAvailable"), (b"false", b"true"),
                         (b"2016/WindowsSettings", b"2016/UnknownSettings"),
                         (b"asm.v3", b"asm.v1")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_manifest(xml.replace(old, new))

    def test_prerelease_requires_both_a_visible_version_and_active_flag(self):
        rc = "1.2.3-rc.1"
        check_version(version_fixture(rc, 2), rc)
        for data, version in ((version_fixture(), rc), (version_fixture(rc), rc),
                              (version_fixture(rc, 2, mask=1), rc), (version_fixture(flags=2), "1.2.3"),
                              (version_fixture(rc, 2), "1.2.3-rc.2")):
            with self.subTest(version=version), self.assertRaises(ValueError):
                check_version(data, version)

    def test_fixed_and_display_versions_must_agree(self):
        data = version_fixture()
        check_version(data, "1.2.3")
        with self.assertRaises(ValueError):
            check_version(data, "1.2.4")
        for bad in (data[:60], bytes(2) + data[2:], data.replace(b"\xbd\x04\xef\xfe", bytes(4)),
                    data.replace(struct.pack("<I", 0x10002), bytes(4), 1),
                    data.replace("1.2.3".encode("utf-16-le"), "9.2.3".encode("utf-16-le"), 1),
                    data.replace("SmoothDeck".encode("utf-16-le"), bytes(20))):
            with self.subTest(size=len(bad)), self.assertRaises(ValueError):
                check_version(bad, "1.2.3")
