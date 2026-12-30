"""Tiny non-executable byte fixtures only. No signing or signature trust is simulated here."""
import struct
import unittest

from check_release import image_layout, require_same_program


def image(with_table=False):
    data = bytearray(1024)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    data[128:132] = b"PE\0\0"
    struct.pack_into("<HH12xHH", data, 132, 0x8664, 1, 240, 0x22)
    head = 152
    struct.pack_into("<H", data, head, 0x20b)
    struct.pack_into("<IIH", data, head+60, 512, 0, 2)
    struct.pack_into("<I", data, head+108, 16)
    struct.pack_into("<II", data, head+240+16, 512, 512)
    if with_table:
        struct.pack_into("<I", data, head+64, 5000)
        struct.pack_into("<II", data, head+144, len(data), 24)
        data.extend(struct.pack("<IHH", 24, 0x200, 2) + b"fixture".ljust(16))
    return bytes(data)


class ImageTests(unittest.TestCase):
    def test_match_initial_bytes_and_reject_changes_to_any_code_or_metadata(self):
        a, b = image(), image(True)
        self.assertIsNone(image_layout(a).certificate)
        self.assertEqual(image_layout(b).certificate, 1024)
        require_same_program(a, b)
        for initial, final in [(a, a), (b, a), (b, b)]:
            with self.assertRaises(ValueError):
                require_same_program(initial, final)
        for index in (28, 150, 450, 512, 900, 1023):
            modified = bytearray(b)
            modified[index] ^= 1
            with self.subTest(index=index), self.assertRaises(ValueError):
                require_same_program(a, modified)

    def test_reject_non_gui_non_amd64_bad_offsets_and_section_overlap(self):
        source = image(True)
        for offset, fmt, replacement in [
            (0, "<H", 0), (60, "<I", 500), (132, "<H", 0x14c), (134, "<H", 0),
            (148, "<H", 120), (150, "<H", 0x2022), (152, "<H", 0x10b),
            (212, "<I", 100), (220, "<H", 3), (260, "<I", 4),
            (296, "<I", 512), (300, "<I", 0), (408, "<I", 520), (412, "<I", 0),
            (1024, "<I", 25), (1024, "<I", 2), (1028, "<H", 0), (1030, "<H", 0),
        ]:
            bad = bytearray(source)
            struct.pack_into(fmt, bad, offset, replacement)
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                image_layout(bad)
        for truncated in (b"", source[:100], source[:-1], source + bytes(1)):
            with self.assertRaises(ValueError):
                image_layout(truncated)
