"""Check the linked EXE's Windows resources without starting the application."""
import ctypes
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import tomllib
from typing import NamedTuple
import xml.etree.ElementTree as ET

VERSION, MANIFEST = 16, 24


class ImageLayout(NamedTuple):
    optional: int
    certificate: int | None


def image_layout(image):
    """Check the final x64 GUI image and bounds without executing any of it."""
    if len(image) < 64 or image[:2] != b"MZ":
        raise ValueError("expected a Windows executable")
    pe, = struct.unpack_from("<I", image, 60)
    opt = pe + 24
    if pe < 64 or opt > len(image) or image[pe:pe+4] != b"PE\0\0":
        raise ValueError("invalid PE signature")
    arch, count, size, flags = struct.unpack_from("<HH12xHH", image, pe + 4)
    headers = opt + size + count*40
    if (arch != 0x8664 or not 1 <= count <= 96 or not flags & 2 or flags & 0x2000
            or size < 152 or headers > len(image) or struct.unpack_from("<H", image, opt)[0] != 0x20b
            or struct.unpack_from("<H", image, opt+68)[0] != 2):
        raise ValueError("expected a Windows GUI x64 PE32+ executable")
    limit, = struct.unpack_from("<I", image, opt+60)
    directories, = struct.unpack_from("<I", image, opt+108)
    if not headers <= limit <= len(image) or not 5 <= directories <= (size - 112) // 8:
        raise ValueError("invalid image header or directory table")
    cert, cert_size = struct.unpack_from("<II", image, opt+144)
    if cert or cert_size:
        if cert < limit or cert % 8 or cert_size < 16 or cert + cert_size != len(image):
            raise ValueError("invalid certificate extent")
        length, revision, kind = struct.unpack_from("<IHH", image, cert)
        if (length < 9 or ((length+7) & ~7) != cert_size or revision != 0x200 or kind != 2
                or any(image[cert+length:])):
            raise ValueError("expected a single embedded Authenticode certificate record")
    for index in range(count):
        length, offset = struct.unpack_from("<II", image, opt+size+index*40+16)
        if length and (offset < limit or offset + length > (cert or len(image))):
            raise ValueError("image section outside the program")
    return ImageLayout(opt, cert or None)


def require_same_program(original, final):
    """Bind a timestamped publication to the original CI bytes.

    This is a content comparison only. Windows must independently authenticate
    the final file and check the publisher against the trusted certificate.
    """
    source, target = image_layout(original), image_layout(final)
    if source.certificate or not target.certificate or source.optional != target.optional:
        raise ValueError("expected an unsigned original and its signed counterpart")
    if target.certificate != ((len(original)+7) & ~7) or any(final[len(original):target.certificate]):
        raise ValueError("unexpected bytes before the certificate")
    header = source.optional
    # The checksum and the certificate directory are the two PE fields
    # updated during normal signing. Every other byte must match.
    for start, end in ((0, header+64), (header+68, header+144), (header+152, len(original))):
        if original[start:end] != final[start:end]:
            raise ValueError("signed executable differs from the verified CI program")


def windows_resources(path):
    dll = ctypes.WinDLL("kernel32", use_last_error=True)
    pointer, dword = ctypes.c_void_p, ctypes.c_uint32

    def bind(name, result, *arguments):
        func = getattr(dll, name)
        func.argtypes, func.restype = arguments, result
        return func

    def checked(result):
        if not result:
            raise ctypes.WinError(ctypes.get_last_error())
        return result

    load = bind("LoadLibraryExW", pointer, ctypes.c_wchar_p, pointer, dword)
    find = bind("FindResourceW", pointer, pointer, pointer, pointer)
    size = bind("SizeofResource", dword, pointer, pointer)
    resource = bind("LoadResource", pointer, pointer, pointer)
    lock = bind("LockResource", pointer, pointer)
    free = bind("FreeLibrary", ctypes.c_int, pointer)
    # LOAD_LIBRARY_AS_IMAGE_RESOURCE | LOAD_LIBRARY_AS_DATAFILE
    module = checked(load(str(path.resolve()), None, 0x22))
    try:
        result = {}
        for kind in (VERSION, MANIFEST):
            handle = checked(find(module, 1, kind))
            length = checked(size(module, handle))
            data = checked(lock(checked(resource(module, handle))))
            result[kind] = ctypes.string_at(data, length)
        return result
    finally:
        free(module)


def unpack_res(data):
    """Read numeric type/name pairs from windres's DWORD-aligned .res stream."""
    result = {}
    pos = 0
    while pos < len(data):
        if len(data) - pos < 32:
            raise ValueError("truncated .res header")
        size, header, tag, kind, name_tag, name = struct.unpack_from("<IIHHHH", data, pos)
        end = pos + header + size
        if header < 32 or header % 4 or end > len(data):
            raise ValueError("invalid .res record length")
        if tag == name_tag == 0xffff and name == 1 and kind in (VERSION, MANIFEST):
            if not size or kind in result:
                raise ValueError(f"empty or repeated Windows resource {kind}")
            result[kind] = data[pos + header:end]
        pos = (end + 3) & ~3
    if set(result) != {VERSION, MANIFEST}:
        raise ValueError("missing version or application manifest in executable")
    return result


def cross_resources(path):
    with tempfile.TemporaryDirectory() as tmp:
        dest = Path(tmp) / "smoothdeck.res"
        subprocess.run(["x86_64-w64-mingw32-windres", "-J", "coff", "-O", "res",
                        "-i", str(path), "-o", str(dest)], check=True)
        return unpack_res(dest.read_bytes())


def check_manifest(data):
    root = ET.fromstring(data)
    ns = {"a": "urn:schemas-microsoft-com:asm.v3",
          "w": "http://schemas.microsoft.com/SMI/2016/WindowsSettings"}
    if root.tag != "{urn:schemas-microsoft-com:asm.v1}assembly":
        raise ValueError("invalid assembly manifest")
    levels = root.findall("a:trustInfo/a:security/a:requestedPrivileges/a:requestedExecutionLevel", ns)
    if (len(levels) != 1 or levels[0].get("level") != "asInvoker"
            or levels[0].get("uiAccess") != "false"):
        raise ValueError("expected asInvoker with uiAccess=false")
    for field, value in (("dpiAwareness", "PerMonitorV2"), ("longPathAware", "true")):
        nodes = root.findall(f"a:application/a:windowsSettings/w:{field}", ns)
        if len(nodes) != 1 or (nodes[0].text or "").strip() != value:
            raise ValueError(f"expected {field}={value}")


def check_version(data, version):
    # winresource encodes major.minor.patch.0 in both VS_FIXEDFILEINFO versions.
    if (len(data) < 92 or data[6:38] != "VS_VERSION_INFO\0".encode("utf-16-le")
            or not 92 <= struct.unpack_from("<H", data)[0] <= len(data)
            or struct.unpack_from("<HH", data, 2) != (52, 0)):
        raise ValueError("malformed VS_VERSION_INFO")
    major, minor, patch = map(int, version.split("+")[0].split("-")[0].split("."))
    pair = ((major << 16) | minor, patch << 16)
    if struct.unpack_from("<6I", data, 40) != (0xFEEF04BD, 0x10000, *pair, *pair):
        raise ValueError(f"expected Windows file and product versions {version}")
    mask, flags = struct.unpack_from("<II", data, 64)
    prerelease = "-" in version.partition("+")[0]
    if bool(flags & 2) != prerelease or (prerelease and not mask & 2):
        raise ValueError(f"wrong Windows prerelease flag for {version}")
    data = data[:struct.unpack_from("<H", data)[0]]
    fields = {"ProductName": "SmoothDeck", "OriginalFilename": "smoothdeck.exe",
              "FileVersion": version, "ProductVersion": version}
    for key, value in fields.items():
        # Each UTF-16 String record starts on a DWORD, with a 6-byte header.
        name = (key + "\0").encode("utf-16-le")
        offset = data.find(name, 92)
        start = (offset + len(name) + 3) & ~3
        expected = (value + "\0").encode("utf-16-le")
        if (offset < 98 or offset % 4 != 2
                or struct.unpack_from("<HHH", data, offset - 6) != (
                    start - offset + 6 + len(expected), len(expected) // 2, 1)
                or data[start:start + len(expected)] != expected):
            raise ValueError(f"expected Windows {key}={value}")


def project_version():
    with (Path(__file__).resolve().parents[1] / "Cargo.toml").open("rb") as cargo:
        return tomllib.load(cargo)["workspace"]["package"]["version"]


def main(path):
    version = project_version()
    image_layout(path.read_bytes())
    resources = windows_resources(path) if os.name == "nt" else cross_resources(path)
    check_manifest(resources[MANIFEST])
    check_version(resources[VERSION], version)
    print(f"Verified {path.name} {version}, asInvoker, PerMonitorV2 and long paths")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
