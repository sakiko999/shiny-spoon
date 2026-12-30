"""Verify the distributable notices against the locked crates, including build dependencies."""
import argparse
from collections import defaultdict
import json
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
LICENSES = ROOT / "docs" / "licenses"
OUTPUT = LICENSES / "Dependencies.txt"


def license_text(path):
    text = path.read_text(encoding="utf8").strip()
    if not text or "permission" not in text.casefold():
        raise ValueError(f"empty or unrecognized terms in {path.name}")
    return "\n".join(line.rstrip() for line in text.splitlines())


def notices(packages):
    groups = defaultdict(list)
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if package["source"] is None and package["name"] in ("deck-core", "deck-win"):
            continue
        name = f'{package["name"]} {package["version"]}'
        terms = package["license"] or ""
        if terms not in {
            "MIT", "Apache-2.0 OR MIT", "MIT OR Apache-2.0", "Unlicense OR MIT",
            "MIT/Apache-2.0", "(MIT OR Apache-2.0) AND Unicode-3.0",
        }:
            raise ValueError(f"review the new license for {name}: {terms}")
        directory = Path(package["manifest_path"]).parent
        files = {p.name.lower(): p for p in directory.iterdir() if p.is_file()}
        source = files.get("license-mit") or files.get("license")
        if source is None:
            raise ValueError(f"missing MIT license for {name}")
        text = license_text(source)
        if "permission is hereby granted" not in text.casefold():
            raise ValueError(f"unrecognized MIT license for {name}")
        groups[text].append(name + " (MIT)")
        if "Unicode-3.0" in terms:
            groups[license_text(files["license-unicode"])].append(name + " (Unicode-3.0)")
        # Data version and license checked against the upstream v0.15.0 tag.
        if package["name"] == "pinyin":
            with (directory / "pinyin-data" / "pinyin.txt").open(encoding="utf8") as stream:
                if stream.readline().strip() != "# version: 0.15.0":
                    raise ValueError("review the updated pinyin-data license")
            groups[text].append("pinyin-data 0.15.0 (MIT)")
    if not groups:
        raise ValueError("no dependency notices")
    result = "SmoothDeck | Dependency notices\n"
    for text, names in groups.items():
        result += "\n" + ("-" * 72) + "\n" + "\n".join(names) + "\n\n" + text + "\n"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="regenerate after reviewing changed licenses")
    args = parser.parse_args()
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform",
         "x86_64-pc-windows-msvc"], cwd=ROOT))
    expected = notices(meta["packages"])
    with (ROOT / "rust-toolchain.toml").open("rb") as toolchain:
        version = tomllib.load(toolchain)["toolchain"]["channel"]
    for name in ("SmoothDeck-MIT.txt", "Apache-2.0.txt", f"Rust-{version}.txt"):
        if not (LICENSES / name).read_bytes().strip():
            raise ValueError(f"missing project or standard library license {name}")
    if args.write:
        OUTPUT.write_text(expected, encoding="utf8", newline="\n")
    if OUTPUT.read_text(encoding="utf8") != expected:
        raise ValueError("dependency notices changed. Review the licenses and run check_notices.py --write")
    print("Verified third-party notices against cargo metadata --locked")


if __name__ == "__main__":
    main()
