"""Build deterministic archives from explicit, in-memory file snapshots."""
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import re
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
BINARY = "target/release/smoothdeck.exe"
COMMON = (
    "packaging/Manage-SmoothDeck.ps1",
    "docs/INSTALLATION.md", "docs/EXTENSIONS.md", "docs/WORKSPACES.md", "docs/THIRD_PARTY.md",
    "docs/licenses/Dependencies.txt", "docs/licenses/Rust-1.90.0.txt",
    "docs/licenses/SmoothDeck-MIT.txt", "docs/licenses/Apache-2.0.txt",
    "examples/workspaces/inventory.example.json", "examples/workspaces/development.json",
    "examples/workspaces/gaming.json", "examples/extensions/check.icon.json",
    "examples/extensions/today.cards.json", "examples/extensions/harbor.theme.json",
)
RESERVED = {"con", "nul", "prn", "aux"} | {f"{p}{i}" for p in ("com", "lpt") for i in range(1, 10)}


def check_name(name):
    for part in name.split("/"):
        if (not re.fullmatch("[a-zA-Z0-9_.-]+", part) or part.endswith(".")
                or part.partition(".")[0].lower() in RESERVED):
            raise ValueError("invalid relative package path")


def source(name):
    check_name(name)
    path = ROOT / name
    if path.resolve(strict=True) != path or not path.is_file():
        raise ValueError(f"unexpected input path {name}")
    return path.read_bytes()


def checksums(files):
    return "".join(f"{sha256(data).hexdigest()}  {name}\n"
                   for name, data in sorted(files.items())).encode("ascii")


def write_zip(output, prefix, files):
    check_name(prefix)
    if "/" in prefix or "SHA256SUMS" in files or not files:
        raise ValueError("expected a single package root and unindexed contents")
    entries = dict(files, SHA256SUMS=checksums(files))
    names = {name.lower() for name in entries}
    if len(names) != len(entries):
        raise ValueError("case-insensitive duplicate")
    stream = BytesIO()
    with ZipFile(stream, "w") as archive:
        for name, data in sorted(entries.items()):
            check_name(name)
            if any(str(parent).replace("\\", "/").lower() in names for parent in Path(name).parents):
                raise ValueError("file and directory collide")
            record = ZipInfo(f"{prefix}/{name}")  # fixed timestamp
            record.create_system = 0
            record.external_attr = 0x20
            archive.writestr(record, data, compress_type=ZIP_DEFLATED)
    with ZipFile(stream) as archive:
        for name, data in entries.items():
            if archive.read(f"{prefix}/{name}") != data:
                raise ValueError(f"archive mismatch for {name}")
    with output.open("xb") as dest:
        dest.write(stream.getbuffer())
    return sha256(stream.getbuffer()).hexdigest()
