"""Check the linked EXE's Windows resources without starting the application."""
import ctypes
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

VERSION, MANIFEST = 16, 24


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
    resources = windows_resources(path) if os.name == "nt" else cross_resources(path)
    check_manifest(resources[MANIFEST])
    check_version(resources[VERSION], version)
    print(f"Verified {path.name} {version}, asInvoker, PerMonitorV2 and long paths")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
