"""Build a path-independent GNU review candidate with a fixed Linux toolchain."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import subprocess
import sys

import check_release

TARGET = "x86_64-pc-windows-gnu"


def build_env(root, output, environ):
    # Keep flags local to this build. Cargo's unit separator preserves spaces
    # and non-ASCII characters in both paths without shell interpolation.
    child = dict(environ)
    cache = Path(child.get("CARGO_HOME") or Path.home() / ".cargo").resolve()
    child.pop("RUSTFLAGS", None)
    child["CARGO_HOME"] = str(cache)
    child["CARGO_TARGET_DIR"] = str(output)
    child["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
        f"--remap-path-prefix={cache}=/cargo",
        f"--remap-path-prefix={root}=/src",
        "-C", "link-arg=-Wl,--no-insert-timestamp",
    ])
    return child


def verify(exe, expected):
    check_release.main(exe)
    data = exe.read_bytes()
    # The DOS header points to the PE signature. TimeDateStamp follows the
    # signature, Machine and NumberOfSections. Reject an ignored linker flag.
    pe = int.from_bytes(data[60:64], "little")
    if (data[:2] != b"MZ" or pe < 64 or pe + 12 > len(data)
            or data[pe:pe + 4] != b"PE\0\0" or data[pe + 8:pe + 12] != bytes(4)):
        raise ValueError("expected a PE header with a zero timestamp")
    actual = sha256(data).hexdigest()
    if expected is not None and actual != expected.lower():
        raise ValueError(f"SHA-256 mismatch, got {actual}")
    return actual


def build(output, expected):
    root = Path(__file__).resolve().parents[1]
    if Path.cwd().resolve() != root:
        raise ValueError("run from the repository root")
    subprocess.run(["cargo", "build", "--release", "--locked", "--target", TARGET, "-p", "deck-win"],
                   env=build_env(root, output, os.environ), check=True)
    exe = output / TARGET / "release" / "smoothdeck.exe"
    return exe, verify(exe, expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path, default=Path("target/gnu-review"))
    parser.add_argument("--expect-sha256", help="fail if the built EXE differs from this digest")
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("use a Linux host with MinGW")
    if args.expect_sha256 is not None and not re.fullmatch("[0-9a-fA-F]{64}", args.expect_sha256):
        parser.error("expected 64 hexadecimal digits for SHA-256")
    try:
        exe, digest = build(args.target_dir.resolve(), args.expect_sha256)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"build_candidate: {error}") from error
    print(f"{digest}  {exe}")


if __name__ == "__main__":
    main()
