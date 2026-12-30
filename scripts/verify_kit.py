"""Check the hand-off offline, without loading code from it or launching SmoothDeck."""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import stat
import tomllib
from zipfile import BadZipFile, ZipFile, ZIP_DEFLATED
import zlib

# Standalone on purpose. This command also works under python -I.
PREFIX = "SmoothDeck-review/"
BINARY = "target/release/smoothdeck.exe"
LIMIT = 64 << 20
REQUIRED = {"SHA256SUMS", "BUILD.json", "Cargo.toml", BINARY, "README.md", "REVIEW.html",
            "docs/GUIDE.html", "docs/ACCEPTANCE.md", ".agent/tasks.json", "scripts/verify_kit.py", "scripts/acceptance.py",
            "scripts/preflight.py", "scripts/check_release.py", "scripts/check_cli.py", "scripts/release_gate.py",
            "packaging/Manage-SmoothDeck.ps1"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def local(path, directory=False):
    info = path.lstat()
    matches = stat.S_ISDIR if directory else stat.S_ISREG
    require(matches(info.st_mode) and not (getattr(info, "st_file_attributes", 0) &
                                           stat.FILE_ATTRIBUTE_REPARSE_POINT),
            "expected an ordinary local file or directory")
    return info.st_size


def read(path, limit):
    require(0 < local(path) <= limit, "file missing, empty or too large")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(0 < len(data) <= limit, "file changed while checking")
    return data


def check_tree(root, files):
    def compare(directory, prefix):
        local(directory, directory=True)
        entries = {name[len(prefix):].partition("/")[0] for name in files if name.startswith(prefix)}
        require(entries == {entry.name for entry in directory.iterdir()},
                "extracted tree has missing or extra files")
        for entry in entries:
            name = prefix + entry
            if name in files:
                expected = files[name]
                require(read(directory / entry, len(expected)) == expected, "changed extracted file")
            else:
                compare(directory / entry, name + "/")

    for parent in root.absolute().parents:
        local(parent, directory=True)
    compare(root, "")


def contents(raw):
    files, used, size = {}, set(), 0
    with ZipFile(BytesIO(raw)) as z:
        require(len(z.infolist()) <= 256, "too many entries")
        for info in z.infolist():
            name = info.filename.removeprefix(PREFIX)
            require(name != info.filename and info.orig_filename == info.filename and
                    name.lower() not in used and 0 < info.file_size <= LIMIT and
                    info.compress_type == ZIP_DEFLATED and info.create_system == 0 and
                    info.external_attr == 0x20 and not info.extra and not info.flag_bits and
                    1 <= len(name.split("/")) <= 8, "unexpected member metadata")
            for part in name.split("/"):
                require(re.fullmatch(r"[A-Za-z0-9_.-]+", part) and not part.endswith(".") and
                        not re.fullmatch(r"(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?", part.lower()),
                        "invalid member path")
            used.add(name.lower())
            size += info.file_size
            require(size <= 2 * LIMIT, "unpacked files too large")
            files[name] = z.read(info)
    require(REQUIRED <= files.keys(), "incomplete review kit")
    require(all(parent.as_posix().lower() not in used for name in files for parent in Path(name).parents),
            "file conflicts with directory")
    index = "".join(f"{sha256(data).hexdigest()}  {name}\n" for name, data in sorted(files.items())
                    if name != "SHA256SUMS")
    require(index.encode("ascii") == files["SHA256SUMS"], "damaged package manifest or file")
    return files


def verify_zip(path, trusted, directory=None):
    require(re.fullmatch("[a-fA-F0-9]{64}", trusted), "supply the trusted ZIP SHA-256")
    raw = read(path, LIMIT*2)
    require(sha256(raw).hexdigest() == trusted.lower(), "untrusted or damaged ZIP")
    files = contents(raw)
    program = sha256(files[BINARY]).hexdigest()
    record = json.loads(files["BUILD.json"])
    version = tomllib.loads(files["Cargo.toml"].decode("utf8"))["workspace"]["package"]["version"]
    require(isinstance(record, dict) and record["source"] in ("local", "github-actions")
            and record["sha256"] == program and record["version"] == version, "wrong executable or version")
    if directory is not None:
        check_tree(directory, files)
    return dict(ok=True, version=version, source=record["source"], files=len(files),
                sha256=program, zipSha256=trusted.lower(), checkedExtraction=directory is not None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--sha256", required=True, help="review ZIP digest obtained independently")
    parser.add_argument("--directory", type=Path, help="also check a fresh SmoothDeck-review directory")
    args = parser.parse_args()
    try:
        report = verify_zip(args.archive, args.sha256, args.directory)
    except (ValueError, KeyError, TypeError, OSError, OverflowError, RuntimeError,
            BadZipFile, zlib.error, EOFError):
        report = dict(ok=False, reason="check the trusted ZIP digest and use a clean, unchanged extraction")
    print(json.dumps(report, indent=2))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
