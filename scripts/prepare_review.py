"""Prepare a local Windows 11 review kit without running the candidate."""
import argparse
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

import check_release


# Only these inputs can accompany the binary. Profiles, VM observations,
# untracked scripts and other build outputs must stay on the developer machine.
ROOT = Path(__file__).resolve().parents[1]
INPUTS = (
    "Cargo.toml", ".agent/tasks.json", "docs/performance/README.md",
    "scripts/queue_tasks.py", "scripts/check_release.py", "scripts/check_cli.py",
    "scripts/benchmark.ps1", "scripts/check_benchmark.py", "scripts/review_evidence.py",
    "tests/windows/README.md", "tests/windows/shell_probe.py", "tests/windows/trial.py",
    "tests/windows/recovery.py", "tests/windows/session.py", "tests/windows/shortcut.py",
    "tests/windows/display.py", "tests/windows/evidence.py",
    "tests/windows/workspace.py", "tests/windows/review_session.py",
)
BINARY = "target/release/smoothdeck.exe"
PREFIX = "SmoothDeck-review/"


def source(name):
    path = ROOT / name
    if path.resolve(strict=True) != path or not path.is_file():
        raise ValueError(f"unexpected input path {name}")
    return path.read_bytes()


def prepare(exe, output):
    if Path.cwd().resolve() != ROOT:
        raise ValueError("run from the repository root")
    binary = exe.read_bytes()
    # Validate a snapshot to avoid packing a different binary if a concurrent
    # build replaces the original between checking resources and writing the ZIP.
    with tempfile.TemporaryDirectory(prefix="deck-resources-") as directory:
        copy = Path(directory) / "smoothdeck.exe"
        copy.write_bytes(binary)
        check_release.main(copy)

    # The guide moves up one level to become the kit's entry point.
    readme = source("docs/VM_REVIEW.md").replace(b"](../tests/", b"](tests/")
    readme = readme.replace(b"](performance/", b"](docs/performance/")
    files = {"README.md": readme, BINARY: binary}
    files.update({name: source(name) for name in INPUTS})
    manifest = "".join(f"{sha256(data).hexdigest()}  {name}\n" for name, data in sorted(files.items()))
    files["SHA256SUMS"] = manifest.encode("ascii")

    stream = BytesIO()
    with ZipFile(stream, "w") as archive:
        for name, data in sorted(files.items()):
            record = ZipInfo(PREFIX + name)  # fixed timestamp
            record.create_system = 0
            record.external_attr = 0x20  # regular DOS archive file
            archive.writestr(record, data, compress_type=ZIP_DEFLATED)
    with ZipFile(stream) as archive:
        for name, data in files.items():
            if archive.read(PREFIX + name) != data:
                raise ValueError(f"archive mismatch for {name}")
    with output.open("xb") as dest:
        dest.write(stream.getbuffer())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("output", type=Path, help="new ZIP path")
    args = parser.parse_args()
    prepare(args.exe, args.output)
    print(f"{sha256(args.output.read_bytes()).hexdigest()}  {args.output.name}")


if __name__ == "__main__":
    main()
